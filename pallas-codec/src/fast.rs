//! Readers for well-formed headers that inline into the decoders of other crates.
//!
//! Each reads an item only when all of its header is there in the expected form. For anything else
//! it calls the [`minicbor::Decoder`] method it is named after, from an unmoved position, so what
//! is accepted and every error stay `minicbor`'s.

use minicbor::{
    Decode, Decoder,
    data::{Tag, Type},
    decode::Error,
};

const UINT: u8 = 0;
const BYTES: u8 = 2;
const ARRAY: u8 = 4;
const MAP: u8 = 5;
const TAG: u8 = 6;

/// Moves past the next header and returns its argument, if it is whole, of this major type and of
/// definite length. Otherwise the position stays.
#[inline]
fn header(d: &mut Decoder<'_>, major: u8) -> Option<u64> {
    let at = d.position();
    let rest = d.input().get(at..)?;
    // Below 32 only for a byte of this major type, and then its low five bits.
    let (n, len) = match rest.first()? ^ (major << 5) {
        n @ 0..=0x17 => (u64::from(n), 1),
        0x18 => (u64::from(*rest.get(1)?), 2),
        0x19 => (
            u64::from(u16::from_be_bytes(*rest.get(1..)?.first_chunk()?)),
            3,
        ),
        0x1a => (
            u64::from(u32::from_be_bytes(*rest.get(1..)?.first_chunk()?)),
            5,
        ),
        0x1b => (u64::from_be_bytes(*rest.get(1..)?.first_chunk()?), 9),
        _ => return None,
    };
    d.set_position(at + len);
    Some(n)
}

#[inline]
pub fn u64(d: &mut Decoder<'_>) -> Result<u64, Error> {
    match header(d, UINT) {
        Some(n) => Ok(n),
        None => d.u64(),
    }
}

#[inline]
pub fn array(d: &mut Decoder<'_>) -> Result<Option<u64>, Error> {
    match header(d, ARRAY) {
        Some(len) => Ok(Some(len)),
        None => d.array(),
    }
}

#[inline]
pub fn map(d: &mut Decoder<'_>) -> Result<Option<u64>, Error> {
    match header(d, MAP) {
        Some(len) => Ok(Some(len)),
        None => d.map(),
    }
}

#[inline]
pub fn tag(d: &mut Decoder<'_>) -> Result<Tag, Error> {
    match header(d, TAG) {
        Some(tag) => Ok(Tag::new(tag)),
        None => d.tag(),
    }
}

#[inline]
pub(crate) fn bytes<'b>(d: &mut Decoder<'b>) -> Result<&'b [u8], Error> {
    let start = d.position();
    if let Some(len) = header(d, BYTES) {
        let at = d.position();
        if let Ok(len) = usize::try_from(len)
            && let Some(bytes) = d.input()[at..].get(..len)
        {
            d.set_position(at + len);
            return Ok(bytes);
        }
        d.set_position(start);
    }
    d.bytes()
}

#[inline]
pub fn datatype(d: &Decoder<'_>) -> Result<Type, Error> {
    match d.input().get(d.position()) {
        Some(0x00..=0x18) => Ok(Type::U8),
        Some(0x40..=0x5b) => Ok(Type::Bytes),
        Some(0x80..=0x9b) => Ok(Type::Array),
        Some(0xa0..=0xbb) => Ok(Type::Map),
        Some(0xc0..=0xdb) => Ok(Type::Tag),
        Some(0xff) => Ok(Type::Break),
        _ => d.datatype(),
    }
}

/// Whether the next item is a break, which it then consumes.
#[inline]
pub(crate) fn take_break(d: &mut Decoder<'_>) -> Result<bool, Error> {
    let found = datatype(d)? == Type::Break;
    if found {
        d.set_position(d.position() + 1);
    }
    Ok(found)
}

/// As `Vec`'s own `Decode`.
#[inline]
pub(crate) fn vec<'b, C, T: Decode<'b, C>>(
    d: &mut Decoder<'b>,
    ctx: &mut C,
) -> Result<Vec<T>, Error> {
    let Some(len) = header(d, ARRAY) else {
        return d.decode_with(ctx);
    };
    // The length is only what the input says: make room for no more than 16 KiB.
    let room = len.min(16 * 1024 / size_of::<T>().max(1) as u64);
    let mut items = Vec::with_capacity(room as usize);
    for _ in 0..len {
        items.push(T::decode(d, ctx)?);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    /// Every first byte, with enough after it for any header and a few bytes of content, cut at
    /// every length.
    fn for_each_input(mut check: impl FnMut(&[u8])) {
        for first in 0..=0xff {
            for rest in [
                [0x00; 11],
                [0xff; 11],
                [0, 0, 0, 0, 0, 0, 0, 2, 0x41, 0x42, 0x43],
            ] {
                let mut bytes = vec![first];
                bytes.extend(rest);
                for end in 0..=bytes.len() {
                    check(&bytes[..end]);
                }
            }
        }
    }

    fn assert_same<'b, T: PartialEq + Debug>(
        bytes: &'b [u8],
        fast: impl Fn(&mut Decoder<'b>) -> Result<T, Error>,
        minicbor: impl Fn(&mut Decoder<'b>) -> Result<T, Error>,
    ) {
        let read = |by: &dyn Fn(&mut Decoder<'b>) -> Result<T, Error>| {
            let mut d = Decoder::new(bytes);
            by(&mut d)
                .map(|value| (value, d.position()))
                .map_err(|e| (e.is_end_of_input(), e.to_string()))
        };
        assert_eq!(read(&fast), read(&minicbor), "{bytes:02x?}");
    }

    #[test]
    fn readers_agree_with_minicbor_on_every_header() {
        for_each_input(|b| {
            assert_same(b, u64, |d| d.u64());
            assert_same(b, bytes, |d| d.bytes());
            assert_same(b, array, |d| d.array());
            assert_same(b, map, |d| d.map());
            assert_same(b, tag, |d| d.tag());
            assert_same(b, |d| datatype(d), |d| d.datatype());
            assert_same(b, take_break, |d| {
                let is_break = d.datatype()? == Type::Break;
                if is_break {
                    d.skip()?;
                }
                Ok(is_break)
            });
        });
    }

    #[test]
    fn a_list_reads_as_vec_reads_it() {
        for bytes in [
            &[0x83, 1, 2, 3][..],
            &[0x9f, 1, 2, 3, 0xff],
            &[0x98, 2, 1, 2],
            &[0x80],
            &[0x9f, 0xff],
            &[0x82, 1, 0x61],
            &[0xa1, 1, 2],
        ] {
            for end in 0..=bytes.len() {
                assert_same(&bytes[..end], |d| vec::<_, u64>(d, &mut ()), |d| d.decode());
            }
        }
    }
}
