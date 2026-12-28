use std::collections::BTreeMap;

use pallas_codec::minicbor::bytes::ByteArray;
use pallas_codec::minicbor::data::{IanaTag, Type};
use pallas_codec::minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};
use pallas_codec::utils::AnyCbor;

use super::{Bitmaps, Message};

/// One window's bitmap, read from eight bytes (MSB-first) or from an integer.
struct Window(u64);

impl<'b> Decode<'b, ()> for Window {
    fn decode(d: &mut Decoder<'b>, ctx: &mut ()) -> Result<Self, decode::Error> {
        if d.datatype()? == Type::Bytes {
            let bytes: ByteArray<8> = d.decode_with(ctx)?;
            Ok(Window(u64::from_be_bytes(*bytes)))
        } else {
            Ok(Window(d.u64()?))
        }
    }
}

/// CBOR-in-CBOR (`#6.24(bytes)`) payload kept verbatim without decoding inner bytes.
struct WrappedBytes(Vec<u8>);

impl<'b> Decode<'b, ()> for WrappedBytes {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut ()) -> Result<Self, decode::Error> {
        if d.tag()? != IanaTag::Cbor.tag() {
            return Err(decode::Error::message(
                "expected tag 24 for leiosfetch transaction",
            ));
        }
        Ok(WrappedBytes(d.bytes()?.to_vec()))
    }
}

impl Encode<()> for Bitmaps {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), encode::Error<W::Error>> {
        // Indefinite-length map matches the Leios node wire convention.
        e.begin_map()?;
        for (k, v) in &self.0 {
            e.u16(*k)?;
            e.bytes(&v.to_be_bytes())?;
        }
        e.end()?;

        Ok(())
    }
}

impl<'b> Decode<'b, ()> for Bitmaps {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut ()) -> Result<Self, decode::Error> {
        let windows = d
            .decode::<BTreeMap<u16, Window>>()?
            .into_iter()
            .map(|(k, Window(v))| (k, v))
            .collect();
        Ok(Bitmaps(windows))
    }
}

impl Encode<()> for Message {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Message::Done => {
                e.array(1)?.u16(0)?;
            }
            Message::BlockRequest(point) => {
                e.array(2)?.u16(1)?;
                e.encode(point)?;
            }
            Message::Block(body) => {
                e.array(2)?.u16(2)?;
                e.tag(IanaTag::Cbor)?;
                e.bytes(body)?;
            }
            Message::BlockTxsRequest(point, bitmaps) => {
                e.array(3)?.u16(3)?;
                e.encode(point)?;
                e.encode(bitmaps)?;
            }
            Message::BlockTxs(txs) => {
                e.array(2)?.u16(4)?;
                e.array(txs.len() as u64)?;
                for tx in txs {
                    e.tag(IanaTag::Cbor)?;
                    e.bytes(tx)?;
                }
            }
        }

        Ok(())
    }
}

impl<'b> Decode<'b, ()> for Message {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut ()) -> Result<Self, decode::Error> {
        let len = d.array()?;
        if len == Some(0) {
            return Err(decode::Error::message(
                "leiosfetch message array must not be empty",
            ));
        }

        let label = d.u16()?;
        let expected_len = match label {
            0 => 1,
            1 | 2 | 4 => 2,
            3 => 3,
            _ => {
                return Err(decode::Error::message(
                    "unknown variant for leiosfetch message",
                ));
            }
        };

        if let Some(n) = len
            && n != expected_len
        {
            return Err(decode::Error::message(
                "unexpected array length for leiosfetch message",
            ));
        }

        let msg = match label {
            0 => Message::Done,
            1 => Message::BlockRequest(d.decode()?),
            2 => {
                let body = if matches!(d.probe().tag(), Ok(tag) if tag == IanaTag::Cbor.tag()) {
                    d.tag()?;
                    d.bytes()?.to_vec()
                } else {
                    d.decode::<AnyCbor>()?.unwrap()
                };
                Message::Block(body)
            }
            3 => {
                let point = d.decode()?;
                let bitmaps = d.decode()?;
                Message::BlockTxsRequest(point, bitmaps)
            }
            4 => {
                let txs: Vec<Vec<u8>> = d
                    .decode::<Vec<WrappedBytes>>()?
                    .into_iter()
                    .map(|WrappedBytes(tx)| tx)
                    .collect();
                if txs.is_empty() {
                    return Err(decode::Error::message(
                        "leiosfetch BlockTxs must contain at least one transaction",
                    ));
                }
                Message::BlockTxs(txs)
            }
            _ => unreachable!("label validated above"),
        };

        if len.is_none() {
            if d.datatype()? != Type::Break {
                return Err(decode::Error::message(
                    "expected break at end of indefinite leiosfetch message array",
                ));
            }
            d.skip()?;
        }

        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::miniprotocols::Point;
    use pallas_codec::minicbor;
    use pallas_codec::utils::KeyValuePairs;
    use pallas_crypto::hash::{Hash, Hasher};

    const W42_BLOCK: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w42/fetch-block.cbor");
    const W42_BLOCK_REQUEST: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w42/fetch-block-request.cbor");
    const W42_TXS_REQUEST: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w42/fetch-block-txs-request.cbor");
    const W42_TXS: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w42/fetch-block-txs.cbor");

    const W49_BLOCK: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w49/fetch-block.cbor");
    const W49_TXS_REQUEST: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w49/fetch-block-txs-request.cbor");
    const W49_TXS: &[u8] =
        include_bytes!("../../../../test_data/leios-rc-2026w49/fetch-block-txs.cbor");

    const CDDL_EXAMPLE_WINDOWS: &[u8] = &[
        0xbf, 0x00, 0x48, 0xe0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x19, 0x01, 0x0b, 0x48,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfc, 0x00, 0xff,
    ];

    fn point() -> Point {
        Point::Specific(99, vec![0xcd; 32])
    }

    fn captured_point() -> Point {
        Point::Specific(
            529,
            hex::decode("17c497727d273e8dbd0bc188752ef8a7334f5fac6dc077324424a5410cc77fc0")
                .unwrap(),
        )
    }

    fn reencode(msg: &Message) -> Vec<u8> {
        minicbor::to_vec(msg).unwrap()
    }

    fn roundtrip_eq(msg: &Message) {
        let bytes = reencode(msg);
        let back: Message = minicbor::decode(&bytes).unwrap();
        assert_eq!(back, *msg);
        assert_eq!(reencode(&back), bytes);
    }

    fn decode_captured(bytes: &[u8]) -> Message {
        let msg: Message = minicbor::decode(bytes).expect("captured message decodes");
        assert_eq!(reencode(&msg), bytes, "re-encodes byte equal");
        msg
    }

    fn wrapped_w42_block() -> Vec<u8> {
        let body = &W42_BLOCK[2..];
        assert_eq!(body.len(), 0x09b1, "fixture precondition");
        [&[0x82, 0x02, 0xd8, 0x18, 0x59, 0x09, 0xb1][..], body].concat()
    }

    fn w49_delivered() -> (Point, Vec<usize>) {
        let Message::Block(eb) = minicbor::decode(W49_BLOCK).unwrap() else {
            panic!("fixture precondition");
        };
        let point = Point::Specific(765_082, Hasher::<256>::hash(&eb).to_vec());
        let references: KeyValuePairs<Hash<32>, u32> = minicbor::decode(&eb).unwrap();
        let Message::BlockTxs(txs) = minicbor::decode(W49_TXS).unwrap() else {
            panic!("fixture precondition");
        };

        let positions: Vec<usize> = txs
            .iter()
            .map(|tx| {
                let id = Hasher::<256>::hash(tx);
                references
                    .iter()
                    .position(|(reference, _)| *reference == id)
                    .expect("each delivered transaction is one of the block's")
            })
            .collect();
        assert!(positions.len() < references.len(), "fixture precondition");
        assert!(
            positions.is_sorted_by(|a, b| a < b),
            "delivered once each in the order requested"
        );
        (point, positions)
    }

    #[test]
    fn message_roundtrips() {
        roundtrip_eq(&Message::Done);
        assert_eq!(reencode(&Message::Done), [0x81, 0x00]);
        roundtrip_eq(&Message::BlockRequest(point()));
        roundtrip_eq(&Message::Block(minicbor::to_vec([1u8, 2]).unwrap()));
        roundtrip_eq(&Message::BlockTxsRequest(
            point(),
            Bitmaps::from_indices([0, 2, 65]),
        ));
        roundtrip_eq(&Message::BlockTxs(vec![
            minicbor::to_vec([8u8, 8, 8]).unwrap(),
        ]));
    }

    #[test]
    fn block_is_written_in_tag_24_and_wrapped_payloads_stay_verbatim() {
        let eb = W42_BLOCK[2..].to_vec();
        assert_eq!(reencode(&Message::Block(eb)), wrapped_w42_block());

        // Each tag 24 byte string holds two CBOR items: 0x01 and 0x02.
        let block = [0x82, 0x02, 0xd8, 0x18, 0x42, 0x01, 0x02];
        let block_txs = [0x82, 0x04, 0x81, 0xd8, 0x18, 0x42, 0x01, 0x02];

        match minicbor::decode(&block).expect("the block decodes") {
            Message::Block(body) => assert_eq!(body, [0x01, 0x02]),
            other => panic!("{other:?}"),
        }
        match minicbor::decode(&block_txs).expect("the transactions decode") {
            Message::BlockTxs(txs) => assert_eq!(txs, [[0x01, 0x02]]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn w42_captures_decode() {
        match decode_captured(W42_BLOCK_REQUEST) {
            Message::BlockRequest(p) => assert_eq!(p, captured_point()),
            other => panic!("{other:?}"),
        }

        let Point::Specific(_, announced) = captured_point() else {
            panic!("fixture precondition");
        };
        for bytes in [W42_BLOCK.to_vec(), wrapped_w42_block()] {
            match minicbor::decode(&bytes).expect("the block decodes") {
                Message::Block(eb) => {
                    assert_eq!(Hasher::<256>::hash(&eb).as_ref(), announced);
                }
                other => panic!("{other:?}"),
            }
        }

        match minicbor::decode(W42_TXS_REQUEST).expect("captured request decodes") {
            Message::BlockTxsRequest(p, bitmaps) => {
                assert_eq!(p, captured_point());
                assert_eq!(bitmaps, Bitmaps::all(67));
            }
            other => panic!("{other:?}"),
        }

        match decode_captured(W42_TXS) {
            Message::BlockTxs(txs) => {
                assert_eq!(txs.len(), 67);
                for tx in &txs {
                    assert_eq!(tx[0], 0x84, "a four element block transaction");
                    assert_eq!(tx[tx.len() - 1], 0xf5, "is_valid last");
                }
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn w49_captures_decode_and_reencode_byte_equal() {
        let (point, positions) = w49_delivered();
        assert_eq!(positions.len(), 6);

        let Message::Block(_) = decode_captured(W49_BLOCK) else {
            panic!("expected Block");
        };

        match decode_captured(W49_TXS_REQUEST) {
            Message::BlockTxsRequest(requested, bitmaps) => {
                assert_eq!(requested, point);
                assert!(bitmaps.0.len() > 1, "fixture precondition");
                assert_eq!(bitmaps, Bitmaps::from_indices(positions));
            }
            other => panic!("{other:?}"),
        }

        match decode_captured(W49_TXS) {
            Message::BlockTxs(txs) => assert_eq!(txs.len(), 6),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn invalid_messages_are_refused() {
        let message_cases: &[(&str, &[u8])] = &[
            ("empty tx list definite", &[0x82, 0x04, 0x80]),
            ("empty tx list indefinite", &[0x82, 0x04, 0x9f, 0xff]),
            (
                "wrong tag on tx",
                &[0x82, 0x04, 0x81, 0xd8, 0x19, 0x41, 0x01],
            ),
            ("unknown message tag", &[0x81, 0x05]),
            ("wrong array arity for done", &[0x82, 0x00, 0x01]),
            ("empty message array", &[0x80]),
            ("indefinite done missing break", &[0x9f, 0x00, 0x01]),
        ];
        for (name, bytes) in message_cases {
            assert!(minicbor::decode::<Message>(bytes).is_err(), "{name}");
        }

        let bitmap_cases: &[(&str, &[u8])] = &[
            (
                "bitmap value shorter than 8 bytes",
                &[0xa1, 0x00, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            ),
            (
                "bitmap value longer than 8 bytes",
                &[
                    0xa1, 0x00, 0x49, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ),
        ];
        for (name, bytes) in bitmap_cases {
            assert!(minicbor::decode::<Bitmaps>(bytes).is_err(), "{name}");
        }
    }

    #[test]
    fn bitmaps_encode_indices_and_cddl_example() {
        let first_three = Bitmaps::from_indices(0..3);
        let expected_first_three = [
            0xbf, 0x00, 0x48, 0xe0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff,
        ];
        assert_eq!(
            minicbor::to_vec(&first_three).unwrap(),
            expected_first_three
        );

        let example = Bitmaps::from_indices((0..3).chain(17088..17142));
        assert_eq!(minicbor::to_vec(&example).unwrap(), CDDL_EXAMPLE_WINDOWS);
        assert_eq!(
            minicbor::decode::<Bitmaps>(CDDL_EXAMPLE_WINDOWS).unwrap(),
            example
        );
    }

    #[test]
    fn bitmaps_all_and_from_indices_windowing() {
        assert_eq!(Bitmaps::all(0).0.len(), 0);
        assert_eq!(Bitmaps::all(1).0.get(&0), Some(&(1u64 << 63)));
        assert_eq!(Bitmaps::all(3).0.get(&0), Some(&0xe000_0000_0000_0000));
        assert_eq!(Bitmaps::all(64).0.get(&0), Some(&u64::MAX));
        let sixty_five = Bitmaps::all(65);
        assert_eq!(sixty_five.0.get(&0), Some(&u64::MAX));
        assert_eq!(sixty_five.0.get(&1), Some(&(1u64 << 63)));

        assert_eq!(
            Bitmaps::from_indices([63usize, 64, 200]).0,
            BTreeMap::from([(0u16, 1u64), (1, 1u64 << 63), (3, 1u64 << 55)])
        );
    }

    #[test]
    fn bitmaps_decode_definite_indefinite_and_duplicate_keys() {
        let cases: &[&[u8]] = &[
            &[0xbf, 0x00, 0x01, 0x01, 0x02, 0xff],
            &[0xa2, 0x00, 0x01, 0x01, 0x02],
            &[
                0xbf, 0x00, 0x48, 0, 0, 0, 0, 0, 0, 0, 1, 0x01, 0x48, 0, 0, 0, 0, 0, 0, 0, 2, 0xff,
            ],
            &[
                0xa2, 0x00, 0x48, 0, 0, 0, 0, 0, 0, 0, 1, 0x01, 0x48, 0, 0, 0, 0, 0, 0, 0, 2,
            ],
        ];
        for bytes in cases {
            let back: Bitmaps = minicbor::decode(bytes).unwrap();
            assert_eq!(back.0.into_iter().collect::<Vec<_>>(), [(0, 1), (1, 2)]);
        }

        // A repeated window key keeps its last bitmap value.
        let mut twice = W42_TXS_REQUEST.to_vec();
        assert_eq!(twice[51], 0x01, "fixture precondition: second window key");
        twice[51] = 0x00;
        match minicbor::decode::<Message>(&twice).expect("the request decodes") {
            Message::BlockTxsRequest(p, bitmaps) => {
                assert_eq!(p, captured_point());
                assert_eq!(
                    bitmaps.0.into_iter().collect::<Vec<_>>(),
                    [(0, 0xe000_0000_0000_0000)]
                );
            }
            other => panic!("{other:?}"),
        }
    }
}
