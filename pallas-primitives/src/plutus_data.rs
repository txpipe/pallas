use pallas_codec::fast;
use pallas_codec::tree::{
    Arity, IndexedNode, MAX_DECODE_DEPTH, TreeDecode, Visit, cmp_tree, decode_tree_with_max_depth,
    fold_tree, walk_tree,
};
use pallas_codec::utils::{Int, KeyValuePairs, decode_bytes_def_or_indef};
use pallas_codec::{
    minicbor::{
        self, Encode,
        data::{IanaTag, Tag, Type},
    },
    utils::MaybeIndefArray,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::{fmt, ops::Deref};

/// The CBOR codec, `Clone`, `Ord` and the canonical JSON rendering never
/// recurse per nesting level, so chain-deep datums decode, encode, copy,
/// compare and render on any stack, and [`pallas_codec::tree`] can traverse
/// them through `IndexedNode`. `Debug`, `Drop` and Serde still recurse.
#[derive(Serialize, Deserialize, Debug)]
pub enum PlutusData {
    Constr(Constr<PlutusData>),
    Map(KeyValuePairs<PlutusData, PlutusData>),
    Array(MaybeIndefArray<PlutusData>),
    BigInt(BigInt),
    BoundedBytes(BoundedBytes),
}

impl PlutusData {
    /// Extracts the `Constr` payload without cloning it.
    ///
    /// Returns the original value unchanged if it has a different variant.
    pub fn into_constr(mut self) -> Result<Constr<Self>, Self> {
        match &mut self {
            Self::Constr(value) => Ok(std::mem::replace(
                value,
                Constr {
                    tag: 121,
                    any_constructor: None,
                    fields: MaybeIndefArray::Def(Vec::new()),
                },
            )),
            _ => Err(self),
        }
    }

    /// Extracts the `Map` payload without cloning it.
    ///
    /// Returns the original value unchanged if it has a different variant.
    pub fn into_map(mut self) -> Result<KeyValuePairs<Self, Self>, Self> {
        match &mut self {
            Self::Map(value) => Ok(std::mem::replace(value, KeyValuePairs::Def(Vec::new()))),
            _ => Err(self),
        }
    }

    /// Extracts the `Array` payload without cloning it.
    ///
    /// Returns the original value unchanged if it has a different variant.
    pub fn into_array(mut self) -> Result<MaybeIndefArray<Self>, Self> {
        match &mut self {
            Self::Array(value) => Ok(std::mem::replace(value, MaybeIndefArray::Def(Vec::new()))),
            _ => Err(self),
        }
    }

    /// Extracts the `BigInt` payload without cloning it.
    ///
    /// Returns the original value unchanged if it has a different variant.
    pub fn into_bigint(mut self) -> Result<BigInt, Self> {
        match &mut self {
            Self::BigInt(value) => Ok(std::mem::replace(value, BigInt::Int(Int::from(0)))),
            _ => Err(self),
        }
    }

    /// Extracts the `BoundedBytes` payload without cloning it.
    ///
    /// Returns the original value unchanged if it has a different variant.
    pub fn into_bounded_bytes(mut self) -> Result<BoundedBytes, Self> {
        match &mut self {
            Self::BoundedBytes(value) => Ok(std::mem::replace(value, Vec::new().into())),
            _ => Err(self),
        }
    }

    /// Encodes this value into the canonical Plutus Core CBOR representation
    /// (`PlutusCore.Data.encodeData` / `serialiseData`) using a heap-backed stack.
    pub fn encode_canonical<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        walk_tree(self, |visit| {
            match visit {
                Visit::Enter(Self::Constr(x)) => {
                    let index = match x.tag {
                        121..=127 => x.tag - 121,
                        1280..=1400 => x.tag - 1280 + 7,
                        102 => x.any_constructor.ok_or_else(|| {
                            minicbor::encode::Error::message(
                                "malformed Constr: missing any_constructor",
                            )
                        })?,
                        other => {
                            return Err(minicbor::encode::Error::message(format!(
                                "malformed Constr: invalid tag {other}"
                            )));
                        }
                    };
                    match index {
                        0..=6 => {
                            e.tag(Tag::new(121 + index))?;
                        }
                        7..=127 => {
                            e.tag(Tag::new(1280 + (index - 7)))?;
                        }
                        _ => {
                            e.tag(Tag::new(102))?;
                            e.array(2)?;
                            e.u64(index)?;
                        }
                    }
                    if x.fields.is_empty() {
                        e.array(0)?;
                    } else {
                        e.begin_array()?;
                    }
                }
                Visit::Exit(Self::Constr(x)) if !x.fields.is_empty() => {
                    e.end()?;
                }
                Visit::Enter(Self::Array(xs)) => {
                    if xs.is_empty() {
                        e.array(0)?;
                    } else {
                        e.begin_array()?;
                    }
                }
                Visit::Exit(Self::Array(xs)) if !xs.is_empty() => {
                    e.end()?;
                }
                Visit::Enter(Self::Map(kvs)) => {
                    e.map(kvs.len() as u64)?;
                }
                Visit::Enter(Self::BigInt(x)) => {
                    encode_canonical_bigint(x, e)?;
                }
                Visit::Enter(Self::BoundedBytes(x)) => {
                    encode_chunked_bytes(x, e)?;
                }
                Visit::Between(_) | Visit::Exit(_) => {}
            }
            Ok(())
        })
    }
}

impl IndexedNode for PlutusData {
    fn child_count(&self) -> usize {
        match self {
            Self::Constr(x) => x.fields.len(),
            Self::Map(kvs) => kvs.len() * 2,
            Self::Array(xs) => xs.len(),
            Self::BigInt(_) | Self::BoundedBytes(_) => 0,
        }
    }

    fn child(&self, index: usize) -> &Self {
        match self {
            Self::Constr(x) => &x.fields[index],
            Self::Map(kvs) => {
                let (k, v) = &kvs[index / 2];
                if index.is_multiple_of(2) { k } else { v }
            }
            Self::Array(xs) => &xs[index],
            Self::BigInt(_) | Self::BoundedBytes(_) => unreachable!("leaves have no children"),
        }
    }
}

fn array<A>(indefinite: bool, items: Vec<A>) -> MaybeIndefArray<A> {
    if indefinite {
        MaybeIndefArray::Indef(items)
    } else {
        MaybeIndefArray::Def(items)
    }
}

/// Pairs up an alternating key, value list.
fn pairs<A>(items: Vec<A>) -> Vec<(A, A)> {
    let mut pairs = Vec::with_capacity(items.len() / 2);
    let mut items = items.into_iter();
    while let (Some(k), Some(v)) = (items.next(), items.next()) {
        pairs.push((k, v));
    }
    pairs
}

fn map(indefinite: bool, pairs: Vec<(PlutusData, PlutusData)>) -> PlutusData {
    PlutusData::Map(if indefinite {
        KeyValuePairs::Indef(pairs)
    } else {
        KeyValuePairs::Def(pairs)
    })
}

/// Copies with a heap-backed stack: a derived clone recurses per nesting
/// level and overflows on chain-deep datums.
impl Clone for PlutusData {
    fn clone(&self) -> Self {
        fold_tree(self, |node, children| match node {
            Self::Constr(x) => Self::Constr(Constr {
                tag: x.tag,
                any_constructor: x.any_constructor,
                fields: array(matches!(x.fields, MaybeIndefArray::Indef(_)), children),
            }),
            Self::Map(kvs) => map(matches!(kvs, KeyValuePairs::Indef(_)), pairs(children)),
            Self::Array(xs) => {
                Self::Array(array(matches!(xs, MaybeIndefArray::Indef(_)), children))
            }
            Self::BigInt(x) => Self::BigInt(x.clone()),
            Self::BoundedBytes(x) => Self::BoundedBytes(x.clone()),
        })
    }
}

impl Eq for PlutusData {}

impl PartialEq for PlutusData {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl PartialOrd for PlutusData {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Orders by variant, then by a node's own data, then by children; the
/// container encoding (definite or indefinite) does not take part.
impl Ord for PlutusData {
    fn cmp(&self, other: &Self) -> Ordering {
        fn rank(x: &PlutusData) -> u8 {
            match x {
                PlutusData::Constr(_) => 0,
                PlutusData::Map(_) => 1,
                PlutusData::Array(_) => 2,
                PlutusData::BigInt(_) => 3,
                PlutusData::BoundedBytes(_) => 4,
            }
        }

        cmp_tree(self, other, |left, right| match (left, right) {
            (Self::Constr(a), Self::Constr(b)) => a.constr_index().cmp(&b.constr_index()),
            (Self::BigInt(a), Self::BigInt(b)) => a.cmp(b),
            (Self::BoundedBytes(a), Self::BoundedBytes(b)) => a.cmp(b),
            _ => rank(left).cmp(&rank(right)),
        })
    }
}

/// Reads the header of a tag 102 constr's list of the constructor index and
/// the fields, which plutus-core (`decodeConstrExtended`) accepts definite
/// with exactly two elements, or indefinite. Returns whether it is
/// indefinite, in which case [`tag_102_pair_end`] must follow the fields.
fn tag_102_pair(d: &mut minicbor::Decoder<'_>) -> Result<bool, minicbor::decode::Error> {
    match d.array()? {
        Some(2) => Ok(false),
        None => Ok(true),
        Some(_) => Err(minicbor::decode::Error::message(
            "expected exactly two elements in a tag 102 constr",
        )),
    }
}

/// Consumes the break that ends an indefinite tag 102 pair.
fn tag_102_pair_end(d: &mut minicbor::Decoder<'_>) -> Result<(), minicbor::decode::Error> {
    if d.datatype()? != Type::Break {
        return Err(minicbor::decode::Error::message(
            "expected exactly two elements in a tag 102 constr",
        ));
    }
    d.skip()
}

// Private wrapper so the tree-decoding builder stays out of the public API.
struct Node(PlutusData);

enum Builder {
    Leaf(PlutusData),
    Open(Open),
}

/// A container whose children are still being decoded. When decoding fails the
/// completed children it owns are released iteratively: `PlutusData` itself
/// drops recursively, and a completed child can be as deep as the input.
struct Open {
    kind: Kind,
    indefinite: bool,
    /// For a map, keys and values alternately.
    children: Vec<PlutusData>,
}

enum Kind {
    Array,
    Map,
    Constr {
        tag: u64,
        any_constructor: Option<u64>,
        /// A tag 102 pair written as an indefinite list, whose break follows
        /// the fields.
        indefinite_pair: bool,
    },
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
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
}

impl<'b, C> TreeDecode<'b, C> for Node {
    type Builder = Builder;

    #[inline]
    fn begin(
        d: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<(Builder, Arity), minicbor::decode::Error> {
        let leaf = |x| Ok((Builder::Leaf(x), Arity::Leaf));
        let open = |kind, len: Option<u64>, arity| {
            let open = Open {
                kind,
                indefinite: len.is_none(),
                children: Vec::new(),
            };
            Ok((Builder::Open(open), arity))
        };

        match fast::datatype(d)? {
            Type::Tag => {
                let position = d.position();
                let tag = fast::tag(d)?.as_u64();
                let (any_constructor, indefinite_pair) = match tag {
                    121..=127 | 1280..=1400 => (None, false),
                    102 => {
                        let indefinite_pair = tag_102_pair(d)?;
                        (Some(fast::u64(d)?), indefinite_pair)
                    }
                    // A bignum.
                    2 | 3 => {
                        d.set_position(position);
                        return leaf(PlutusData::BigInt(d.decode_with(ctx)?));
                    }
                    _ => {
                        return Err(minicbor::decode::Error::message(
                            "unknown tag for plutus data tag",
                        ));
                    }
                };
                let kind = Kind::Constr {
                    tag,
                    any_constructor,
                    indefinite_pair,
                };
                let len = fast::array(d)?;
                open(kind, len, len.into())
            }
            Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::Int => leaf(PlutusData::BigInt(d.decode_with(ctx)?)),
            Type::Map | Type::MapIndef => {
                let len = fast::map(d)?;
                let arity = match len {
                    Some(pairs) => Arity::Fixed(pairs.checked_mul(2).ok_or_else(|| {
                        minicbor::decode::Error::message("plutus data map too long")
                    })?),
                    None => Arity::Indefinite,
                };
                open(Kind::Map, len, arity)
            }
            Type::Bytes | Type::BytesIndef => leaf(PlutusData::BoundedBytes(d.decode_with(ctx)?)),
            Type::Array | Type::ArrayIndef => {
                let len = fast::array(d)?;
                open(Kind::Array, len, len.into())
            }
            any => Err(minicbor::decode::Error::message(format!(
                "bad cbor data type ({any:?}) for plutus data"
            ))),
        }
    }

    #[inline]
    fn child(builder: &mut Builder, child: Node) -> Result<(), minicbor::decode::Error> {
        match builder {
            Builder::Open(open) => open.children.push(child.0),
            Builder::Leaf(_) => unreachable!("leaves report Arity::Leaf"),
        }
        Ok(())
    }

    #[inline]
    fn end(
        builder: Builder,
        d: &mut minicbor::Decoder<'b>,
        _: &mut C,
    ) -> Result<Node, minicbor::decode::Error> {
        let mut open = match builder {
            Builder::Leaf(data) => return Ok(Node(data)),
            Builder::Open(open) => open,
        };
        // Checked while `open` still owns the children, so that a chain-deep one
        // is released iteratively by its drop.
        match open.kind {
            Kind::Constr {
                indefinite_pair: true,
                ..
            } => tag_102_pair_end(d)?,
            Kind::Map if open.children.len() % 2 != 0 => {
                return Err(minicbor::decode::Error::message(
                    "plutus data map ended after a key",
                ));
            }
            _ => {}
        }
        let children = std::mem::take(&mut open.children);
        Ok(Node(match open.kind {
            Kind::Array => PlutusData::Array(array(open.indefinite, children)),
            Kind::Map => map(open.indefinite, pairs(children)),
            Kind::Constr {
                tag,
                any_constructor,
                ..
            } => PlutusData::Constr(Constr {
                tag,
                any_constructor,
                fields: array(open.indefinite, children),
            }),
        }))
    }
}

/// Decodes with a heap-backed stack: datums nest as deep as a transaction
/// has bytes, and a decoder that recurses per level overflows the thread
/// stack well before that.
impl<'b, C> minicbor::decode::Decode<'b, C> for PlutusData {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        decode_tree_with_max_depth::<C, Node>(d, ctx, MAX_DECODE_DEPTH).map(|node| node.0)
    }
}

/// Writes a definite or indefinite array header.
fn array_header<W: minicbor::encode::Write>(
    e: &mut minicbor::Encoder<W>,
    items: &MaybeIndefArray<PlutusData>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    match items {
        MaybeIndefArray::Def(xs) => e.array(xs.len() as u64)?,
        MaybeIndefArray::Indef(_) => e.begin_array()?,
    };
    Ok(())
}

/// Encodes with a heap-backed stack, for the same reason decoding does. The
/// bytes match what [`Constr`], [`KeyValuePairs`] and [`MaybeIndefArray`]
/// write on their own.
impl<C> minicbor::encode::Encode<C> for PlutusData {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        walk_tree(self, |visit| {
            match visit {
                Visit::Enter(Self::Constr(x)) => {
                    e.tag(Tag::new(x.tag))?;
                    if x.tag == 102 {
                        e.array(2)?;
                        e.u64(x.any_constructor.unwrap_or_default())?;
                    }
                    array_header(e, &x.fields)?;
                }
                Visit::Enter(Self::Array(xs)) => array_header(e, xs)?,
                Visit::Enter(Self::Map(KeyValuePairs::Def(kvs))) => {
                    e.map(kvs.len() as u64)?;
                }
                Visit::Enter(Self::Map(KeyValuePairs::Indef(_))) => {
                    e.begin_map()?;
                }
                Visit::Enter(Self::BigInt(x)) => {
                    e.encode_with(x, ctx)?;
                }
                Visit::Enter(Self::BoundedBytes(x)) => {
                    e.encode_with(x, ctx)?;
                }
                Visit::Exit(
                    Self::Constr(Constr {
                        fields: MaybeIndefArray::Indef(_),
                        ..
                    })
                    | Self::Array(MaybeIndefArray::Indef(_))
                    | Self::Map(KeyValuePairs::Indef(_)),
                ) => {
                    e.end()?;
                }
                Visit::Between(_) | Visit::Exit(_) => {}
            }
            Ok(())
        })
    }
}

/*
big_int = int / big_uint / big_nint ; New
big_uint = #6.2(bounded_bytes) ; New
big_nint = #6.3(bounded_bytes) ; New
 */

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum BigInt {
    Int(Int),
    BigUInt(BoundedBytes),
    BigNInt(BoundedBytes),
}

impl Eq for BigInt {}

impl PartialEq for BigInt {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        fn to_bytes(i: &BigInt) -> (bool, Vec<u8>) {
            match i {
                BigInt::Int(i) => {
                    let i = Into::<i128>::into(*i);
                    (
                        i < 0,
                        i.abs()
                            .to_be_bytes()
                            .into_iter()
                            .skip_while(|b| b == &0)
                            .collect(),
                    )
                }
                BigInt::BigUInt(bs) => {
                    (false, bs.iter().skip_while(|b| b == &&0).copied().collect())
                }
                BigInt::BigNInt(bs) => {
                    (true, bs.iter().skip_while(|b| b == &&0).copied().collect())
                }
            }
        }

        let (left_is_negative, left) = to_bytes(self);

        let (right_is_negative, right) = to_bytes(other);

        if left.is_empty() && right.is_empty() {
            return Ordering::Equal;
        }

        if left_is_negative && !right_is_negative {
            return Ordering::Less;
        }

        if !left_is_negative && right_is_negative {
            return Ordering::Greater;
        }

        let when_positives = match left.len().cmp(&right.len()) {
            Ordering::Equal => left.cmp(&right),
            ordering => ordering,
        };

        if left_is_negative && right_is_negative {
            when_positives.reverse()
        } else {
            when_positives
        }
    }
}

impl<'b, C> minicbor::decode::Decode<'b, C> for BigInt {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let datatype = d.datatype()?;

        match datatype {
            minicbor::data::Type::U8
            | minicbor::data::Type::U16
            | minicbor::data::Type::U32
            | minicbor::data::Type::U64
            | minicbor::data::Type::I8
            | minicbor::data::Type::I16
            | minicbor::data::Type::I32
            | minicbor::data::Type::I64
            | minicbor::data::Type::Int => Ok(Self::Int(d.decode_with(ctx)?)),
            minicbor::data::Type::Tag => {
                let tag = d.tag()?;
                if tag == IanaTag::PosBignum.tag() {
                    Ok(Self::BigUInt(d.decode_with(ctx)?))
                } else if tag == IanaTag::NegBignum.tag() {
                    Ok(Self::BigNInt(d.decode_with(ctx)?))
                } else {
                    Err(minicbor::decode::Error::message(
                        "invalid cbor tag for big int",
                    ))
                }
            }
            _ => Err(minicbor::decode::Error::message(
                "invalid cbor data type for big int",
            )),
        }
    }
}

impl<C> minicbor::encode::Encode<C> for BigInt {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match self {
            BigInt::Int(x) => {
                e.encode_with(x, ctx)?;
            }
            BigInt::BigUInt(x) => {
                e.tag(IanaTag::PosBignum)?;
                e.encode_with(x, ctx)?;
            }
            BigInt::BigNInt(x) => {
                e.tag(IanaTag::NegBignum)?;
                e.encode_with(x, ctx)?;
            }
        };

        Ok(())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Constr<A> {
    pub tag: u64,
    pub any_constructor: Option<u64>,
    pub fields: MaybeIndefArray<A>,
}

impl<A: Ord> Eq for Constr<A> {}

impl<A: Ord> PartialEq for Constr<A> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl<A: Ord> PartialOrd for Constr<A> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<A: Ord> Ord for Constr<A> {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.constr_index().cmp(&other.constr_index()) {
            Ordering::Equal => self.fields.deref().cmp(other.fields.deref()),
            ordering => ordering,
        }
    }
}

impl<A> Constr<A> {
    pub fn constr_index(&self) -> u64 {
        match self.tag {
            121..=127 => self.tag - 121,
            1280..=1400 => self.tag - 1280 + 7,
            102 => self
                .any_constructor
                .unwrap_or_else(|| panic!("malformed Constr: missing 'any_constructor'")),
            tag => panic!("malformed Constr: invalid tag {tag:?}"),
        }
    }
}

impl<'b, C, A> minicbor::decode::Decode<'b, C> for Constr<A>
where
    A: minicbor::decode::Decode<'b, C>,
{
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let tag = d.tag()?;
        let x = tag.as_u64();
        match x {
            121..=127 | 1280..=1400 => Ok(Constr {
                tag: x,
                fields: d.decode_with(ctx)?,
                any_constructor: None,
            }),
            102 => {
                let indefinite_pair = tag_102_pair(d)?;
                let constr = Constr {
                    tag: x,
                    any_constructor: Some(d.decode_with(ctx)?),
                    fields: d.decode_with(ctx)?,
                };
                if indefinite_pair {
                    tag_102_pair_end(d)?;
                }
                Ok(constr)
            }
            _ => Err(minicbor::decode::Error::message(
                "bad tag code for plutus data",
            )),
        }
    }
}

impl<C, A> minicbor::encode::Encode<C> for Constr<A>
where
    A: minicbor::encode::Encode<C>,
{
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.tag(Tag::new(self.tag))?;

        match self.tag {
            102 => {
                let x = (self.any_constructor.unwrap_or_default(), &self.fields);
                e.encode_with(x, ctx)?;
                Ok(())
            }
            _ => {
                e.encode_with(&self.fields, ctx)?;
                Ok(())
            }
        }
    }
}

/// Defined to encode PlutusData bytestring as it is done in the canonical
/// plutus implementation
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(into = "String")]
#[serde(try_from = "String")]
pub struct BoundedBytes(Vec<u8>);

impl From<Vec<u8>> for BoundedBytes {
    fn from(xs: Vec<u8>) -> Self {
        BoundedBytes(xs)
    }
}

impl From<BoundedBytes> for Vec<u8> {
    fn from(b: BoundedBytes) -> Self {
        b.0
    }
}

impl Deref for BoundedBytes {
    type Target = Vec<u8>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl TryFrom<String> for BoundedBytes {
    type Error = hex::FromHexError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let v = hex::decode(value)?;
        Ok(BoundedBytes(v))
    }
}

impl From<BoundedBytes> for String {
    fn from(b: BoundedBytes) -> Self {
        hex::encode(b.deref())
    }
}

impl fmt::Display for BoundedBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes: Vec<u8> = self.clone().into();

        f.write_str(&hex::encode(bytes))
    }
}

fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&b| b != 0) {
        Some(pos) => &bytes[pos..],
        None => &[],
    }
}

fn encode_chunked_bytes<W: minicbor::encode::Write>(
    bs: &[u8],
    e: &mut minicbor::Encoder<W>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    // Match Plutus Core's 64-byte chunking rule for definite/indefinite byte strings.
    const CHUNK_SIZE: usize = 64;
    if bs.len() <= CHUNK_SIZE {
        e.bytes(bs)?;
    } else {
        e.begin_bytes()?;
        for chunk in bs.chunks(CHUNK_SIZE) {
            e.bytes(chunk)?;
        }
        e.end()?;
    }
    Ok(())
}

fn encode_canonical_bigint<W: minicbor::encode::Write>(
    x: &BigInt,
    e: &mut minicbor::Encoder<W>,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    match x {
        BigInt::Int(v) => {
            let n = i128::from(*v);
            if n >= 0 {
                e.u64(n as u64)?;
            } else {
                e.int(minicbor::data::Int::try_from(n).expect("CBOR int range"))?;
            }
        }
        BigInt::BigUInt(bs) => {
            let stripped = strip_leading_zeros(bs);
            if stripped.len() <= 8 {
                let val = stripped
                    .iter()
                    .fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
                e.u64(val)?;
            } else {
                e.tag(IanaTag::PosBignum)?;
                encode_chunked_bytes(stripped, e)?;
            }
        }
        BigInt::BigNInt(bs) => {
            let stripped = strip_leading_zeros(bs);
            if stripped.len() <= 8 {
                let u = stripped
                    .iter()
                    .fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
                let n = -1i128 - i128::from(u);
                e.int(minicbor::data::Int::try_from(n).expect("CBOR negative int range"))?;
            } else {
                e.tag(IanaTag::NegBignum)?;
                encode_chunked_bytes(stripped, e)?;
            }
        }
    }
    Ok(())
}

impl<C> Encode<C> for BoundedBytes {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        encode_chunked_bytes(self.deref(), e)
    }
}

impl<'b, C> minicbor::decode::Decode<'b, C> for BoundedBytes {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        decode_bytes_def_or_indef(d, ctx).map(|bytes| BoundedBytes::from(bytes.into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BigInt, BoundedBytes, Constr, KeyValuePairs, MaybeIndefArray};
    use proptest::{prelude::*, strategy::Just};
    use test_case::test_case;

    /// Nesting below the decode depth cap, with a level to spare for the
    /// tests that wrap it in one more node.
    const DEEP: usize = pallas_codec::MAX_DECODE_DEPTH - 2;

    prop_compose! {
        pub(crate) fn any_bounded_bytes()(
            bytes in any::<Vec<u8>>(),
        ) -> BoundedBytes {
            BoundedBytes::from(bytes)
        }
    }

    pub(crate) fn any_bigint() -> impl Strategy<Value = BigInt> {
        prop_oneof![
            any::<i64>().prop_map(|i| BigInt::Int(i.into())),
            any_bounded_bytes().prop_map(BigInt::BigUInt),
            any_bounded_bytes().prop_map(BigInt::BigNInt),
        ]
    }

    fn any_constr(depth: u8) -> impl Strategy<Value = Constr<PlutusData>> {
        let any_constr_tag = prop_oneof![
            (Just(102), any::<u64>().prop_map(Some)),
            (121_u64..=127, Just(None)),
            (1280_u64..=1400, Just(None))
        ];

        let any_fields = prop::collection::vec(any_plutus_data(depth - 1), 0..depth as usize);

        (any_constr_tag, any_fields, any::<bool>()).prop_map(
            |((tag, any_constructor), fields, is_def)| Constr {
                tag,
                any_constructor,
                fields: if is_def {
                    MaybeIndefArray::Def(fields)
                } else {
                    MaybeIndefArray::Indef(fields)
                },
            },
        )
    }

    fn any_plutus_data(depth: u8) -> BoxedStrategy<PlutusData> {
        let int = any_bigint().prop_map(PlutusData::BigInt);

        let bytes = any_bounded_bytes().prop_map(PlutusData::BoundedBytes);

        if depth > 0 {
            let constr = any_constr(depth).prop_map(PlutusData::Constr);

            let array = (
                any::<bool>(),
                prop::collection::vec(any_plutus_data(depth - 1), 0..depth as usize),
            )
                .prop_map(|(is_def, xs)| {
                    PlutusData::Array(if is_def {
                        MaybeIndefArray::Def(xs)
                    } else {
                        MaybeIndefArray::Indef(xs)
                    })
                });

            let map = (
                any::<bool>(),
                prop::collection::vec(
                    (any_plutus_data(depth - 1), any_plutus_data(depth - 1)),
                    0..depth as usize,
                ),
            )
                .prop_map(|(is_def, kvs)| {
                    PlutusData::Map(if is_def {
                        KeyValuePairs::Def(kvs)
                    } else {
                        KeyValuePairs::Indef(kvs)
                    })
                });

            prop_oneof![int, bytes, constr, array, map].boxed()
        } else {
            prop_oneof![int, bytes].boxed()
        }
    }

    proptest! {
        #[test]
        fn cbor_roundtrip(original_data in any_plutus_data(3)) {
            let bytes = minicbor::to_vec(&original_data).unwrap();
            let data: PlutusData = minicbor::decode(&bytes).unwrap();
            assert_eq!(data, original_data);
        }

        #[test]
        fn clone_preserves_value_and_encoding(original_data in any_plutus_data(3)) {
            let copy = original_data.clone();
            assert_eq!(copy, original_data);
            assert_eq!(minicbor::to_vec(&copy).unwrap(), minicbor::to_vec(&original_data).unwrap());
        }
    }

    #[cfg(feature = "json")]
    proptest! {
        #[test]
        fn json_string_matches_json_value(data in any_plutus_data(3)) {
            use crate::ToCanonicalJson;
            assert_eq!(data.to_json_string(), data.to_json().to_string());
        }
    }

    fn alter_array(
        array: &mut MaybeIndefArray<PlutusData>,
        depth: usize,
        alter: impl FnOnce(Vec<PlutusData>) -> Vec<PlutusData>,
    ) {
        let old = std::mem::replace(array, MaybeIndefArray::Def(Vec::new()));
        *array = match old {
            MaybeIndefArray::Def(xs) if depth > 1 => MaybeIndefArray::Def(alter(xs)),
            MaybeIndefArray::Def(xs) => MaybeIndefArray::Indef(xs),
            MaybeIndefArray::Indef(xs) if depth > 1 => MaybeIndefArray::Indef(alter(xs)),
            MaybeIndefArray::Indef(xs) => MaybeIndefArray::Def(xs),
        };
    }

    /// Swap some Def to Indef (or vice-versa), in an existing PlutusData. The
    /// 'depth' parameter is used to avoid always changing the outer-most
    /// layer, but also try to alter some nested element, if any.
    fn alter_any_encoding(mut data: PlutusData, depth: usize) -> PlutusData {
        let alter_kvs = |kvs: Vec<(PlutusData, PlutusData)>| -> Vec<(PlutusData, PlutusData)> {
            kvs.into_iter()
                .map(|(k, v)| {
                    (
                        alter_any_encoding(k, depth - 1),
                        alter_any_encoding(v, depth - 1),
                    )
                })
                .collect()
        };

        let alter_vec = |xs: Vec<PlutusData>| -> Vec<PlutusData> {
            xs.into_iter()
                .map(|x| alter_any_encoding(x, depth - 1))
                .collect()
        };

        match &mut data {
            PlutusData::BigInt(_) | PlutusData::BoundedBytes(_) => {}
            PlutusData::Map(m) => {
                let old = std::mem::replace(m, KeyValuePairs::Def(Vec::new()));
                *m = match old {
                    KeyValuePairs::Def(xs) if depth > 1 => KeyValuePairs::Def(alter_kvs(xs)),
                    KeyValuePairs::Def(xs) => KeyValuePairs::Indef(xs),
                    KeyValuePairs::Indef(xs) if depth > 1 => KeyValuePairs::Indef(alter_kvs(xs)),
                    KeyValuePairs::Indef(xs) => KeyValuePairs::Def(xs),
                };
            }
            PlutusData::Array(xs) => alter_array(xs, depth, alter_vec),
            PlutusData::Constr(c) => alter_array(&mut c.fields, depth, alter_vec),
        }
        data
    }

    proptest! {
        #[test]
        fn equals_list_irrespective_of_encoding((depth, left) in (1..=3_usize, any_plutus_data(3))) {
            let right = alter_any_encoding(left.clone(), depth);
            assert_eq!(left, right);
            assert_eq!(right, left);
        }
    }

    fn int(i: i64) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(i.into()))
    }

    fn biguint(bs: &[u8]) -> PlutusData {
        PlutusData::BigInt(BigInt::BigUInt(BoundedBytes::from(bs.to_vec())))
    }

    fn bignint(bs: &[u8]) -> PlutusData {
        PlutusData::BigInt(BigInt::BigNInt(BoundedBytes::from(bs.to_vec())))
    }

    fn bytes(bs: &[u8]) -> PlutusData {
        PlutusData::BoundedBytes(BoundedBytes::from(bs.to_vec()))
    }

    fn array_def(xs: &[PlutusData]) -> PlutusData {
        PlutusData::Array(MaybeIndefArray::Def(xs.to_vec()))
    }

    fn array_indef(xs: &[PlutusData]) -> PlutusData {
        PlutusData::Array(MaybeIndefArray::Indef(xs.to_vec()))
    }

    fn map_def(kvs: &[(PlutusData, PlutusData)]) -> PlutusData {
        PlutusData::Map(KeyValuePairs::Def(kvs.to_vec()))
    }

    fn map_indef(kvs: &[(PlutusData, PlutusData)]) -> PlutusData {
        PlutusData::Map(KeyValuePairs::Indef(kvs.to_vec()))
    }

    fn constr(tag: u64, fields: &[PlutusData]) -> PlutusData {
        PlutusData::Constr(Constr {
            tag,
            any_constructor: None,
            fields: MaybeIndefArray::Def(fields.to_vec()),
        })
    }

    fn constr_any(any_constructor: u64, fields: &[PlutusData]) -> PlutusData {
        PlutusData::Constr(Constr {
            tag: 102,
            any_constructor: Some(any_constructor),
            fields: MaybeIndefArray::Def(fields.to_vec()),
        })
    }

    fn decode_hex(cbor: &str) -> Result<PlutusData, minicbor::decode::Error> {
        minicbor::decode(&hex::decode(cbor).unwrap())
    }

    fn assert_same_encoding(cbor: &str, expected: PlutusData) {
        let decoded = decode_hex(cbor).unwrap();
        assert_eq!(decoded, expected);
        assert_eq!(
            hex::encode(minicbor::to_vec(&decoded).unwrap()),
            hex::encode(minicbor::to_vec(&expected).unwrap())
        );
    }

    #[test]
    fn tag_102_definite_pair() {
        // 102([128, []])
        assert_same_encoding("d86682188080", constr_any(128, &[]));
    }

    #[test]
    fn tag_102_indefinite_pair() {
        // 102([_ 128, [1]])
        assert_same_encoding("d8669f18808101ff", constr_any(128, &[int(1)]));
    }

    #[test]
    fn tag_102_indefinite_pair_followed_by_a_sibling() {
        // [_ 102([_ 128, []]), 5]
        assert_same_encoding(
            "9fd8669f188080ff05ff",
            array_indef(&[constr_any(128, &[]), int(5)]),
        );
        // [102([_ 128, []]), 5]
        assert_same_encoding(
            "82d8669f188080ff05",
            array_def(&[constr_any(128, &[]), int(5)]),
        );
        // {102([_ 128, []]): 5}
        assert_same_encoding(
            "a1d8669f188080ff05",
            map_def(&[(constr_any(128, &[]), int(5))]),
        );
    }

    #[test]
    fn tag_102_indefinite_pair_without_a_break() {
        // At the end of the input.
        assert!(decode_hex("d8669f188080").is_err());
        // Followed by a sibling.
        assert!(decode_hex("9fd8669f18808005ff").is_err());
    }

    #[test]
    fn tag_102_constr_on_its_own() {
        let decode =
            |cbor: &str| minicbor::decode::<Constr<PlutusData>>(&hex::decode(cbor).unwrap());
        assert_eq!(decode("d8669f18808101ff").unwrap().fields.len(), 1);
        assert!(decode("d8669f188080").is_err());
        assert!(decode("d8669f18808001ff").is_err());
        assert!(decode("d8668318808001").is_err());
    }

    #[test]
    fn tag_102_indefinite_list_of_three() {
        assert!(decode_hex("d8669f18808001ff").is_err());
    }

    #[test]
    fn tag_102_definite_list_of_other_lengths() {
        assert!(decode_hex("d86680").is_err());
        assert!(decode_hex("d866811880").is_err());
        assert!(decode_hex("d8668318808001").is_err());
    }

    // Bytes <-> ...
    #[test_case(bytes(&[]), bytes(&[]) => Ordering::Equal)]
    #[test_case(bytes(&[1, 2, 3]), bytes(&[4, 5, 6]) => Ordering::Less)]
    #[test_case(bytes(&[1, 2, 3]), bytes(&[1, 2, 3]) => Ordering::Equal)]
    #[test_case(bytes(&[4, 5, 6]), bytes(&[1, 2, 3]) => Ordering::Greater)]
    #[test_case(bytes(&[1, 2, 3]), bytes(&[2, 2, 3]) => Ordering::Less)]
    #[test_case(bytes(&[1, 2, 3]), bytes(&[1, 2]) => Ordering::Greater)]
    #[test_case(bytes(&[2, 2]), bytes(&[1, 2, 3]) => Ordering::Greater)]
    #[test_case(bytes(&[]), constr(121, &[]) => Ordering::Greater)]
    #[test_case(bytes(&[]), map_def(&[]) => Ordering::Greater)]
    #[test_case(bytes(&[]), map_indef(&[]) => Ordering::Greater)]
    #[test_case(bytes(&[]), array_def(&[]) => Ordering::Greater)]
    #[test_case(bytes(&[]), array_indef(&[]) => Ordering::Greater)]
    #[test_case(bytes(&[]), int(0) => Ordering::Greater)]
    // Int <-> ...
    #[test_case(int(42), int(14) => Ordering::Greater)]
    #[test_case(int(14), int(14) => Ordering::Equal)]
    #[test_case(int(14), int(42) => Ordering::Less)]
    #[test_case(int(0), int(-1) => Ordering::Greater)]
    #[test_case(int(-2), int(-1) => Ordering::Less)]
    #[test_case(int(0), biguint(&[0]) => Ordering::Equal)]
    #[test_case(int(14), biguint(&[14]) => Ordering::Equal)]
    #[test_case(int(14), biguint(&[42]) => Ordering::Less)]
    #[test_case(biguint(&[14]), int(42) => Ordering::Less)]
    #[test_case(biguint(&[42]), int(14) => Ordering::Greater)]
    #[test_case(biguint(&[14, 255]), int(42) => Ordering::Greater)]
    #[test_case(bignint(&[0]), int(0) => Ordering::Equal)]
    #[test_case(bignint(&[14, 255]), int(-42) => Ordering::Less)]
    #[test_case(biguint(&[]), int(0) => Ordering::Equal)]
    #[test_case(biguint(&[0, 0, 1]), int(1) => Ordering::Equal)]
    #[test_case(int(0), constr(121, &[]) => Ordering::Greater)]
    #[test_case(int(0), map_def(&[]) => Ordering::Greater)]
    #[test_case(int(0), map_indef(&[]) => Ordering::Greater)]
    #[test_case(int(0), array_def(&[]) => Ordering::Greater)]
    #[test_case(int(0), array_indef(&[]) => Ordering::Greater)]
    #[test_case(int(0), bytes(&[]) => Ordering::Less)]
    // Array <-> ...
    #[test_case(array_def(&[]), array_def(&[]) => Ordering::Equal)]
    #[test_case(array_def(&[]), array_indef(&[]) => Ordering::Equal)]
    #[test_case(array_indef(&[]), array_def(&[]) => Ordering::Equal)]
    #[test_case(array_def(&[int(14), int(42)]), array_def(&[int(14), int(42)]) => Ordering::Equal)]
    #[test_case(array_def(&[int(14), int(42)]), array_def(&[int(15)]) => Ordering::Less)]
    #[test_case(array_def(&[int(14), int(42)]), array_def(&[int(1), int(2), int(3)]) => Ordering::Greater)]
    #[test_case(array_def(&[int(14), int(42)]), array_indef(&[int(14), int(42)]) => Ordering::Equal)]
    #[test_case(array_indef(&[int(14), int(42)]), array_def(&[int(15)]) => Ordering::Less)]
    #[test_case(array_def(&[int(14), int(42)]), array_indef(&[int(1), int(2), int(3)]) => Ordering::Greater)]
    #[test_case(array_def(&[]), constr(121, &[]) => Ordering::Greater)]
    #[test_case(array_def(&[]), map_def(&[]) => Ordering::Greater)]
    #[test_case(array_def(&[]), map_indef(&[]) => Ordering::Greater)]
    #[test_case(array_def(&[]), int(0) => Ordering::Less)]
    #[test_case(array_def(&[]), bytes(&[]) => Ordering::Less)]
    // Map <--> ...
    #[test_case(map_def(&[]), map_def(&[]) => Ordering::Equal)]
    #[test_case(map_def(&[]), map_indef(&[]) => Ordering::Equal)]
    #[test_case(map_indef(&[]), map_def(&[]) => Ordering::Equal)]
    #[test_case(
        map_def(&[(int(14), int(42))]),
        map_def(&[(int(14), int(41))])
        => Ordering::Greater
    )]
    #[test_case(
        map_def(&[(int(14), int(41))]),
        map_def(&[(int(14), int(42))])
        => Ordering::Less
    )]
    #[test_case(
        map_def(&[(int(14), int(42))]),
        map_def(&[(int(14), int(42))])
        => Ordering::Equal
    )]
    #[test_case(
        map_def(&[(int(14), int(42))]),
        map_indef(&[(int(14), int(42)), (int(1), int(999))])
        => Ordering::Less
    )]
    #[test_case(
        map_def(&[(int(15), int(42))]),
        map_indef(&[(int(14), int(42)), (int(1), int(999))])
        => Ordering::Greater
    )]
    #[test_case(map_def(&[]), constr(121, &[]) => Ordering::Greater)]
    #[test_case(map_def(&[]), array_def(&[]) => Ordering::Less)]
    #[test_case(map_def(&[]), array_indef(&[]) => Ordering::Less)]
    #[test_case(map_def(&[]), int(0) => Ordering::Less)]
    #[test_case(map_def(&[]), bytes(&[]) => Ordering::Less)]
    // Constr <-->
    #[test_case(constr(121, &[]), constr(121, &[]) => Ordering::Equal)]
    #[test_case(constr(122, &[]), constr(121, &[]) => Ordering::Greater)]
    #[test_case(constr(122, &[]), constr(121, &[int(999)]) => Ordering::Greater)]
    #[test_case(constr(126, &[int(999)]), constr(1281, &[]) => Ordering::Less)]
    #[test_case(constr_any(0, &[]), constr(121, &[]) => Ordering::Equal)]
    #[test_case(constr_any(1, &[]), constr(121, &[]) => Ordering::Greater)]
    #[test_case(constr_any(7, &[int(14)]), constr(1280, &[]) => Ordering::Greater)]
    #[test_case(constr_any(7, &[int(14)]), constr(1281, &[]) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), map_def(&[]) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), map_indef(&[]) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), array_def(&[]) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), array_indef(&[]) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), int(0) => Ordering::Less)]
    #[test_case(constr_any(121, &[]), bytes(&[]) => Ordering::Less)]
    fn ordering(left: PlutusData, right: PlutusData) -> Ordering {
        left.cmp(&right)
    }

    fn nested(level: &[u8], depth: usize, leaf: &[u8], close: &[u8]) -> Vec<u8> {
        let mut bytes = level.repeat(depth);
        bytes.extend_from_slice(leaf);
        bytes.extend(close.repeat(depth));
        bytes
    }

    fn depth_of(data: &PlutusData) -> usize {
        let mut depth = 0;
        let mut cursor = data;
        loop {
            let next = match cursor {
                PlutusData::Array(xs) => xs.first(),
                PlutusData::Map(kvs) => kvs.first().map(|(_, v)| v),
                PlutusData::Constr(c) => c.fields.first(),
                _ => return depth,
            };
            let Some(next) = next else { return depth };
            cursor = next;
            depth += 1;
        }
    }

    /// One level of nesting per shape: definite and indefinite arrays,
    /// single-entry maps, and both constructor encodings.
    const SHAPES: &[(&[u8], &[u8])] = &[
        (&[0x81], &[]),
        (&[0x9f], &[0xff]),
        (&[0xa1, 0x00], &[]),
        (&[0xd8, 0x79, 0x81], &[]),
        (&[0xd8, 0x66, 0x82, 0x00, 0x81], &[]),
    ];

    #[test]
    fn a_datum_cut_short_asks_for_more_input() {
        // A constr of a map, a list of either length form and a tag 102 pair.
        let bytes = hex::decode("d8799fa1014102829f03ff80d8669f189f9fd87a80ffffff").unwrap();
        for end in 0..bytes.len() - 1 {
            let error = minicbor::decode::<PlutusData>(&bytes[..end]).unwrap_err();
            assert!(error.is_end_of_input(), "cut at {end}: {error}");
        }
    }

    #[test]
    fn a_datum_cut_short_at_the_depth_limit_asks_for_more_input() {
        // The header of a negative number, without the byte that decides its type.
        let mut bytes = vec![0x9f; pallas_codec::MAX_DECODE_DEPTH];
        bytes.push(0x38);
        let error = minicbor::decode::<PlutusData>(&bytes).unwrap_err();
        assert!(error.is_end_of_input(), "{error}");
    }

    #[test]
    fn decodes_deep_nesting_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                for (level, close) in SHAPES {
                    let depth = DEEP;
                    let bytes = nested(level, depth, &[0x00], close);
                    let data: PlutusData = minicbor::decode(&bytes).unwrap();
                    // Drop still recurses; leak so only decoding is under test.
                    let data = std::mem::ManuallyDrop::new(data);
                    assert_eq!(depth_of(&data), depth, "shape {level:02x?}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn clones_and_encodes_deep_nesting_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                for (level, close) in SHAPES {
                    let depth = DEEP;
                    let bytes = nested(level, depth, &[0x00], close);
                    let data: PlutusData = minicbor::decode(&bytes).unwrap();
                    // Drop still recurses; leak so only the operations under
                    // test run.
                    let data = std::mem::ManuallyDrop::new(data);
                    assert_eq!(
                        minicbor::to_vec(&*data).unwrap(),
                        bytes,
                        "shape {level:02x?}"
                    );
                    let copy = std::mem::ManuallyDrop::new(PlutusData::clone(&data));
                    assert_eq!(depth_of(&copy), depth, "shape {level:02x?}");
                    assert_eq!(
                        minicbor::to_vec(&*copy).unwrap(),
                        bytes,
                        "shape {level:02x?}"
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn compares_deep_nesting_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                for (level, close) in SHAPES {
                    let depth = DEEP;
                    let same = nested(level, depth, &[0x00], close);
                    let bigger = nested(level, depth, &[0x01], close);
                    let deeper = nested(level, depth + 1, &[0x00], close);
                    let decode = |bytes: &[u8]| {
                        std::mem::ManuallyDrop::new(minicbor::decode::<PlutusData>(bytes).unwrap())
                    };
                    let (a, b, c, d) = (
                        decode(&same),
                        decode(&same),
                        decode(&bigger),
                        decode(&deeper),
                    );
                    assert!(*a == *b, "shape {level:02x?}");
                    assert_eq!(a.cmp(&c), Ordering::Less, "shape {level:02x?}");
                    // Containers rank before integers, so at the depth where
                    // one tree holds its leaf and the other a container, the
                    // deeper tree is the smaller one.
                    assert_eq!(a.cmp(&d), Ordering::Greater, "shape {level:02x?}");
                    assert_eq!(d.cmp(&a), Ordering::Less, "shape {level:02x?}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn rejects_malformed_deep_nesting_and_cleans_up_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                for (level, close) in SHAPES {
                    // Cut before the leaf, so no subtree completes, and cut
                    // the last byte, which for indefinite shapes leaves a
                    // completed deep child for error cleanup to release.
                    let bytes = nested(level, DEEP, &[0x00], close);
                    for cut in [level.len() * DEEP, bytes.len() - 1] {
                        assert!(
                            minicbor::decode::<PlutusData>(&bytes[..cut]).is_err(),
                            "shape {level:02x?} cut at {cut}"
                        );
                    }
                }

                // A parent expecting two children: the first is complete and
                // deep, the second is missing or malformed.
                for tail in [&[][..], &[0xff][..]] {
                    let mut bytes = vec![0x82];
                    bytes.extend(nested(&[0x81], DEEP, &[0x00], &[]));
                    bytes.extend_from_slice(tail);
                    assert!(minicbor::decode::<PlutusData>(&bytes).is_err());
                }

                // Constructors that fail after a complete, deep field: one
                // with its second field missing, and a tag 102 pair that
                // never closes.
                for head in [&[0xd8, 0x79, 0x82][..], &[0xd8, 0x66, 0x9f, 0x00, 0x81][..]] {
                    let mut bytes = head.to_vec();
                    bytes.extend(nested(&[0x81], DEEP, &[0x00], &[]));
                    assert!(
                        minicbor::decode::<PlutusData>(&bytes).is_err(),
                        "constructor {head:02x?}"
                    );
                }

                // A parent missing its second child after a complete child
                // whose map keys nest deeply.
                let mut bytes = vec![0x82];
                bytes.extend(nested(&[0xa1], DEEP, &[0x00], &[0x00]));
                assert!(minicbor::decode::<PlutusData>(&bytes).is_err());

                // An indefinite map that breaks right after a complete, deep
                // key: the dangling key is released during error cleanup.
                for (level, close) in SHAPES {
                    let mut bytes = vec![0xbf];
                    bytes.extend(nested(level, DEEP, &[0x00], close));
                    bytes.push(0xff);
                    assert!(
                        minicbor::decode::<PlutusData>(&bytes).is_err(),
                        "dangling key of shape {level:02x?}"
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn preserves_container_encodings_and_rejects_dangling_keys() {
        for hex in [
            "9f00ff",
            "bf0001ff",
            "a10001",
            "d87981 00",
            "d866 82 05 9f00ff",
        ] {
            let bytes = hex::decode(hex.replace(' ', "")).unwrap();
            let data: PlutusData = minicbor::decode(&bytes).unwrap();
            assert_eq!(minicbor::to_vec(&data).unwrap(), bytes, "{hex}");
        }
        assert!(minicbor::decode::<PlutusData>(&hex::decode("bf00ff").unwrap()).is_err());
        assert!(minicbor::decode::<PlutusData>(&hex::decode("a100").unwrap()).is_err());
    }

    fn encode_canonical_vec(data: &PlutusData) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut enc = minicbor::Encoder::new(&mut buf);
        data.encode_canonical(&mut enc).unwrap();
        buf
    }

    fn drain_data(root: PlutusData) {
        let mut pending = vec![root];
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

    #[test]
    fn encode_canonical_matches_stability_vectors() {
        let auction_hex =
            "d8799f581cbd99a373075d42fe4ac9109515e46303d0940cb9620bf058b87986a9d87980ff";
        let auction = PlutusData::Constr(Constr {
            tag: 121,
            any_constructor: None,
            fields: MaybeIndefArray::Def(vec![
                bytes(
                    &hex::decode("bd99a373075d42fe4ac9109515e46303d0940cb9620bf058b87986a9")
                        .unwrap(),
                ),
                constr(121, &[]),
            ]),
        });
        assert_eq!(hex::encode(encode_canonical_vec(&auction)), auction_hex);

        let future_hex =
            "d8799fd8799f9fd8799f409fd8799f4019084bffffffff9fd8799f409fd8799f401908afffffffffffff";
        let future = constr(
            121,
            &[constr(
                121,
                &[
                    array_def(&[constr(
                        121,
                        &[
                            bytes(&[]),
                            array_def(&[constr(121, &[bytes(&[]), int(2123)])]),
                        ],
                    )]),
                    array_def(&[constr(
                        121,
                        &[
                            bytes(&[]),
                            array_def(&[constr(121, &[bytes(&[]), int(2223)])]),
                        ],
                    )]),
                ],
            )],
        );
        assert_eq!(hex::encode(encode_canonical_vec(&future)), future_hex);
    }

    #[test]
    fn encode_canonical_normalizes_containers_tags_and_bigints() {
        assert_eq!(encode_canonical_vec(&array_indef(&[])), vec![0x80]);
        assert_eq!(encode_canonical_vec(&array_def(&[])), vec![0x80]);
        assert_eq!(
            encode_canonical_vec(&array_def(&[int(1), int(2)])),
            hex::decode("9f0102ff").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&map_indef(&[(int(1), bytes(&[0xaa]))])),
            hex::decode("a10141aa").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&map_indef(&[])),
            hex::decode("a0").unwrap()
        );

        // Non-canonical tag 102 constructors collapse to tags 121..=127 / 1280..=1400.
        assert_eq!(
            encode_canonical_vec(&constr_any(0, &[])),
            hex::decode("d87980").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&constr_any(7, &[])),
            hex::decode("d9050080").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&constr_any(128, &[])),
            hex::decode("d86682188080").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&constr_any(u64::MAX, &[int(0)])),
            hex::decode("d866821bffffffffffffffff9f00ff").unwrap()
        );

        // Non-canonical BigInt forms collapse to minimal CBOR integers or stripped bignums.
        assert_eq!(encode_canonical_vec(&biguint(&[])), vec![0x00]);
        assert_eq!(encode_canonical_vec(&biguint(&[0, 0, 5])), vec![0x05]);
        assert_eq!(encode_canonical_vec(&bignint(&[])), vec![0x20]);
        assert_eq!(
            encode_canonical_vec(&bignint(&[0xff; 8])),
            hex::decode("3bffffffffffffffff").unwrap()
        );
        assert_eq!(
            encode_canonical_vec(&bignint(&[1, 0, 0, 0, 0, 0, 0, 0, 0])),
            hex::decode("c349010000000000000000").unwrap()
        );

        // 64-byte vs 65-byte vs 129-byte chunking for bignums and bytes.
        let b64 = vec![0xab; 64];
        let b65 = vec![0xab; 65];
        let b129 = vec![0xab; 129];
        assert_eq!(
            encode_canonical_vec(&biguint(&b64)),
            [&hex::decode("c25840").unwrap()[..], &b64[..]].concat()
        );
        assert_eq!(
            encode_canonical_vec(&biguint(&b65)),
            [
                &hex::decode("c25f5840").unwrap()[..],
                &b64[..],
                &[0x41, 0xab, 0xff]
            ]
            .concat()
        );
        assert_eq!(
            encode_canonical_vec(&bignint(&b129)),
            [
                &hex::decode("c35f5840").unwrap()[..],
                &b64[..],
                &hex::decode("5840").unwrap()[..],
                &b64[..],
                &[0x41, 0xab, 0xff],
            ]
            .concat()
        );
        assert_eq!(
            encode_canonical_vec(&bytes(&b64)),
            [&hex::decode("5840").unwrap()[..], &b64[..]].concat()
        );
        assert_eq!(
            encode_canonical_vec(&bytes(&b65)),
            [
                &hex::decode("5f5840").unwrap()[..],
                &b64[..],
                &[0x41, 0xab, 0xff]
            ]
            .concat()
        );

        // Malformed Constr fails gracefully instead of panicking.
        let missing_any = PlutusData::Constr(Constr {
            tag: 102,
            any_constructor: None,
            fields: MaybeIndefArray::Def(vec![]),
        });
        let mut buf = Vec::new();
        assert!(
            missing_any
                .encode_canonical(&mut minicbor::Encoder::new(&mut buf))
                .is_err()
        );
    }

    #[test]
    fn encode_canonical_handles_deep_nesting_on_2mib_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let depth = 10_000usize;
                let mut cur = int(1);
                for _ in 0..depth {
                    cur = PlutusData::Array(MaybeIndefArray::Def(vec![cur]));
                }
                let encoded = encode_canonical_vec(&cur);
                assert_eq!(encoded.len(), depth * 2 + 1);
                assert_eq!(encoded[depth], 0x01);
                drain_data(cur);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
