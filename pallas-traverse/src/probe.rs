//! Lightweight inspection of block data without full CBOR decoding

use pallas_codec::minicbor::{data::Token, decode::Tokenizer};

#[cfg(feature = "unstable")]
use pallas_codec::{
    minicbor::{self, data::Type},
    scan::Scanner,
};

use crate::Era;

#[derive(Debug)]
pub enum Outcome {
    Matched(Era),
    EpochBoundary,
    Inconclusive,
}

/// Which transaction family a CBOR value's top-level array layout matches.
///
/// Alonzo through Conway put the validity flag third; Dijkstra puts it last in
/// blocks and omits it in three-element mempool transactions.
#[cfg(feature = "unstable")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TxShape {
    /// `[body, witness_set, auxiliary_data/ nil, bool, ...]`, Dijkstra's
    /// `block_transaction`.
    DijkstraBlock,
    /// `[body, witness_set, auxiliary_data/ nil]`, Dijkstra's
    /// `mempool_transaction`.
    DijkstraMempool,
    /// `[body, witness_set, bool, auxiliary_data/ nil, ...]`, which is every
    /// era from Alonzo through Conway, and the four-element form Dijkstra's
    /// mempool rule tolerates when the flag is `true`.
    ValidityThird,
    /// A shape no post-Byron transaction rule describes (including Byron
    /// transactions and malformed or truncated CBOR).
    Other,
}

/// Skip one complete CBOR data item iteratively so deeply nested payloads never
/// recurse on the call stack.
#[cfg(feature = "unstable")]
fn skip_item(d: &mut minicbor::Decoder<'_>) -> Result<(), minicbor::decode::Error> {
    let start = d.position();
    let mut scanner = Scanner::default();
    match scanner.scan(&d.input()[start..]) {
        Ok(Some(len)) => {
            d.set_position(start + len);
            Ok(())
        }
        Ok(None) => Err(minicbor::decode::Error::end_of_input()),
        Err(_) => Err(minicbor::decode::Error::message("invalid CBOR item")),
    }
}

/// Read a transaction's top-level layout without decoding its body, witness
/// set or auxiliary data.
#[cfg(feature = "unstable")]
pub(crate) fn tx_shape(cbor: &[u8]) -> TxShape {
    fn read(cbor: &[u8]) -> Result<TxShape, minicbor::decode::Error> {
        let mut d = minicbor::Decoder::new(cbor);
        let len = d.array()?;

        if let Some(n) = len
            && n < 3
        {
            return Ok(TxShape::Other);
        }

        // Body and witness set are maps in every post-Byron era; Byron starts
        // with an array.
        if !matches!(d.datatype()?, Type::Map | Type::MapIndef) {
            return Ok(TxShape::Other);
        }
        skip_item(&mut d)?;

        if !matches!(d.datatype()?, Type::Map | Type::MapIndef) {
            return Ok(TxShape::Other);
        }
        skip_item(&mut d)?;

        let third = d.datatype()?;
        if third == Type::Break {
            return Ok(TxShape::Other);
        }

        if third == Type::Bool {
            return Ok(match len {
                Some(3) => TxShape::Other,
                Some(_) => TxShape::ValidityThird,
                None => {
                    d.bool()?;
                    if d.datatype()? == Type::Break {
                        TxShape::Other
                    } else {
                        TxShape::ValidityThird
                    }
                }
            });
        }

        if len == Some(3) {
            return Ok(TxShape::DijkstraMempool);
        }

        skip_item(&mut d)?;

        if len.is_none() && d.datatype()? == Type::Break {
            return Ok(TxShape::DijkstraMempool);
        }

        Ok(if d.datatype()? == Type::Bool {
            TxShape::DijkstraBlock
        } else {
            TxShape::Other
        })
    }

    read(cbor).unwrap_or(TxShape::Other)
}

// Executes a very lightweight inspection of the initial tokens of the CBOR
// block payload to extract the tag of the block wrapper which defines the era
// of the contained bytes.
pub fn block_era(cbor: &[u8]) -> Outcome {
    let mut tokenizer = Tokenizer::new(cbor);

    if !matches!(tokenizer.next(), Some(Ok(Token::Array(2)))) {
        return Outcome::Inconclusive;
    }

    match tokenizer.next() {
        Some(Ok(Token::U8(variant))) => match variant {
            0 => Outcome::EpochBoundary,
            1 => Outcome::Matched(Era::Byron),
            2 => Outcome::Matched(Era::Shelley),
            3 => Outcome::Matched(Era::Allegra),
            4 => Outcome::Matched(Era::Mary),
            5 => Outcome::Matched(Era::Alonzo),
            6 => Outcome::Matched(Era::Babbage),
            7 => Outcome::Matched(Era::Conway),
            #[cfg(feature = "unstable")]
            8 => Outcome::Matched(Era::Dijkstra),
            _ => Outcome::Inconclusive,
        },
        _ => Outcome::Inconclusive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genesis_block_detected() {
        let block_str = include_str!("../../test_data/genesis.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::EpochBoundary));
    }

    #[test]
    fn byron_block_detected() {
        let block_str = include_str!("../../test_data/byron1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Byron)));
    }

    #[test]
    fn shelley_block_detected() {
        let block_str = include_str!("../../test_data/shelley1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Shelley)));
    }

    #[test]
    fn allegra_block_detected() {
        let block_str = include_str!("../../test_data/allegra1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Allegra)));
    }

    #[test]
    fn mary_block_detected() {
        let block_str = include_str!("../../test_data/mary1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Mary)));
    }

    #[test]
    fn alonzo_block_detected() {
        let block_str = include_str!("../../test_data/alonzo1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Alonzo)));
    }

    #[test]
    fn babbage_block_detected() {
        let block_str = include_str!("../../test_data/babbage1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Babbage)));
    }

    #[test]
    fn conway_block_detected() {
        let block_str = include_str!("../../test_data/conway1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Conway)));
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn dijkstra_block_detected() {
        let block_str = include_str!("../../test_data/dijkstra1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Matched(Era::Dijkstra)));
    }

    #[cfg(not(feature = "unstable"))]
    #[test]
    fn dijkstra_block_is_inconclusive_without_the_feature() {
        let block_str = include_str!("../../test_data/dijkstra1.block");
        let bytes = hex::decode(block_str).unwrap();

        let inference = block_era(bytes.as_slice());

        assert!(matches!(inference, Outcome::Inconclusive));
    }

    #[cfg(feature = "unstable")]
    fn first_tx_bytes(block_str: &str) -> Vec<u8> {
        let cbor = hex::decode(block_str).unwrap();
        let block = crate::MultiEraBlock::decode(&cbor).unwrap();
        block.txs().first().unwrap().encode()
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn the_validity_flag_position_tells_the_two_four_element_shapes_apart() {
        let dijkstra = first_tx_bytes(include_str!("../../test_data/dijkstra3.block"));
        assert_eq!(tx_shape(&dijkstra), TxShape::DijkstraBlock);

        let conway = first_tx_bytes(include_str!("../../test_data/conway1.block"));
        assert_eq!(tx_shape(&conway), TxShape::ValidityThird);

        let babbage = first_tx_bytes(include_str!("../../test_data/babbage6.block"));
        assert_eq!(tx_shape(&babbage), TxShape::ValidityThird);

        let byron = hex::decode(include_str!("../../test_data/byron1.tx").trim()).unwrap();
        assert_eq!(tx_shape(&byron), TxShape::Other);
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn a_three_element_transaction_is_the_mempool_shape() {
        let dijkstra = first_tx_bytes(include_str!("../../test_data/dijkstra3.block"));
        let block_tx: pallas_primitives::dijkstra::BlockTransaction =
            minicbor::decode(&dijkstra).unwrap();

        let mempool = minicbor::to_vec(block_tx.to_mempool_transaction()).unwrap();
        assert_eq!(tx_shape(&mempool), TxShape::DijkstraMempool);

        let mut legacy = block_tx.to_mempool_transaction();
        legacy.is_valid_supplied = true;
        let flagged = minicbor::to_vec(&legacy).unwrap();
        assert_eq!(tx_shape(&flagged), TxShape::ValidityThird);
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn an_indefinite_array_is_read_by_the_same_rules_as_a_definite_one() {
        let dijkstra = first_tx_bytes(include_str!("../../test_data/dijkstra3.block"));
        let tx: pallas_primitives::dijkstra::BlockTransaction =
            minicbor::decode(&dijkstra).unwrap();

        let body = tx.transaction_body.raw_cbor();
        let witnesses = tx.transaction_witness_set.raw_cbor();
        let post_alonzo_aux =
            crate::testing::post_alonzo_aux_data(&crate::testing::native_script_pubkey(1), None);

        for aux in [&[0xf6][..], &[0xf7][..], post_alonzo_aux.as_slice()] {
            for (items, shape) in [
                (vec![body, witnesses, aux], TxShape::DijkstraMempool),
                (vec![body, witnesses, &[0xf5], aux], TxShape::ValidityThird),
                (vec![body, witnesses, &[0xf4], aux], TxShape::ValidityThird),
                (vec![body, witnesses, aux, &[0xf5]], TxShape::DijkstraBlock),
                (vec![body, witnesses, aux, &[0xf4]], TxShape::DijkstraBlock),
            ] {
                let definite = [&[0x80 + items.len() as u8][..], &items.concat()].concat();
                let indefinite = [&[0x9f][..], &items.concat(), &[0xff]].concat();
                assert_eq!(tx_shape(&definite), shape);
                assert_eq!(tx_shape(&indefinite), shape);
            }
        }
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn a_shape_no_rule_describes_is_reported_as_other() {
        for bytes in [
            // an empty array
            vec![0x80],
            // a two element array
            vec![0x82, 0xa0, 0xa0],
            // non-map body or witness set
            vec![0x84, 0x01, 0xa0, 0xf6, 0xf5],
            vec![0x84, 0xa0, 0x01, 0xf6, 0xf5],
            // a map rather than an array
            vec![0xa0],
            // three elements with a bool third
            vec![0x83, 0xa0, 0xa0, 0xf5],
            vec![0x9f, 0xa0, 0xa0, 0xf5, 0xff],
            // four elements with no bool at either position
            vec![0x84, 0xa0, 0xa0, 0xf6, 0x01],
            vec![0x9f, 0xa0, 0xa0, 0xf6, 0x01, 0xff],
            // truncated inputs
            vec![0x84],
            vec![0x83, 0xa0],
            vec![0x9f, 0xa0, 0xa0, 0xf5],
            // an empty indefinite array
            vec![0x9f, 0xff],
            // an indefinite array of two elements
            vec![0x9f, 0xa0, 0xa0, 0xff],
            // an indefinite array with no break
            vec![0x9f, 0xa0, 0xa0, 0xf6],
        ] {
            assert_eq!(tx_shape(&bytes), TxShape::Other, "{}", hex::encode(&bytes));
        }
    }

    #[cfg(feature = "unstable")]
    #[test]
    fn deeply_nested_witness_and_auxiliary_items_are_probed_on_a_2mib_stack() {
        let depth = 8_000;
        let mut deep_def = vec![0x81; depth];
        deep_def.push(0x00);

        let mut deep_indef = Vec::with_capacity(depth * 2 + 1);
        deep_indef.resize(depth, 0x9f);
        deep_indef.push(0x00);
        deep_indef.resize(depth * 2 + 1, 0xff);

        for deep in [deep_def, deep_indef] {
            let body = crate::testing::minimal_body();
            let witnesses = crate::testing::witness_set_with_plutus_data(&[&deep]);
            let deep_aux = [&[0xa1, 0x01][..], &deep].concat();

            let cases = vec![
                (
                    crate::testing::conway_tx(&body, &witnesses, None, true),
                    TxShape::ValidityThird,
                ),
                (
                    crate::testing::dijkstra_block_tx(&body, &witnesses, Some(&deep_aux), true),
                    TxShape::DijkstraBlock,
                ),
                (
                    crate::testing::dijkstra_mempool_tx(&body, &witnesses, Some(&deep_aux)),
                    TxShape::DijkstraMempool,
                ),
                (
                    [&[0x9f][..], &body, &witnesses, &deep_aux, &[0xf5, 0xff]].concat(),
                    TxShape::DijkstraBlock,
                ),
                (
                    [&[0x9f][..], &body, &witnesses, &deep_aux, &[0xff]].concat(),
                    TxShape::DijkstraMempool,
                ),
            ];

            std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn(move || {
                    for (bytes, expected) in cases {
                        assert_eq!(tx_shape(&bytes), expected);
                    }
                })
                .expect("spawn 2 MiB thread")
                .join()
                .expect("probing deep transactions must not overflow a 2 MiB stack");
        }
    }
}
