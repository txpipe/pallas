//! Check announced Leios endorser blocks and inline their transactions into certifying Dijkstra blocks.
//!
//! A certifying Dijkstra block arrives over node-to-node protocols with an empty
//! transaction list in its body. Consumers verify the endorser block bytes
//! against the previous header's announcement, verify each fetched transaction
//! against the decoded reference map, and splice the raw transactions into the
//! block body without re-encoding anything else.

use pallas_codec::{
    minicbor::{self, data::Type},
    scan::Scanner,
};
use pallas_crypto::hash::{Hash, Hasher};
use pallas_primitives::{Nullable, dijkstra};

use crate::MultiEraBlock;

const DIJKSTRA_BLOCK_TAG: u16 = 8;

/// Errors returned while checking an endorser block or inlining its transactions.
#[cfg(feature = "dijkstra")]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The endorser block's byte length did not match the announcement's `eb_size`.
    #[error("endorser block size mismatch: expected {expected} bytes, got {actual}")]
    EndorserBlockSizeMismatch {
        /// The byte length announced in the previous header.
        expected: u32,
        /// The byte length actually received.
        actual: usize,
    },

    /// The endorser block's Blake2b-256 digest did not match the announcement's `eb_hash`.
    #[error("endorser block hash mismatch: expected {expected}, got {actual}")]
    EndorserBlockHashMismatch {
        /// The digest announced in the previous header.
        expected: Hash<32>,
        /// The digest computed over the received bytes.
        actual: Hash<32>,
    },

    /// The endorser block bytes did not decode cleanly as a single CBOR reference map.
    #[error("invalid endorser block: {0}")]
    InvalidEndorserBlock(String),

    /// The number of received transactions did not match the endorser block reference map.
    #[error("transaction count mismatch: expected {expected}, got {actual}")]
    TransactionCountMismatch {
        /// The number of references in the endorser block.
        expected: usize,
        /// The number of transaction byte slices provided.
        actual: usize,
    },

    /// A transaction matched a reference announced at a different position.
    #[error(
        "transaction at index {index} is out of order: expected {expected}, got {actual} (announced at index {announced_index})"
    )]
    TransactionOutOfOrder {
        /// The position where the transaction was supplied.
        index: usize,
        /// The digest expected at `index`.
        expected: Hash<32>,
        /// The digest computed over the supplied bytes.
        actual: Hash<32>,
        /// The position in the reference map where `actual` was announced.
        announced_index: usize,
    },

    /// A transaction's byte length did not match its announced size.
    #[error("transaction {index} size mismatch: expected {expected} bytes, got {actual}")]
    TransactionSizeMismatch {
        /// The position of the transaction in the reference map.
        index: usize,
        /// The byte length recorded in the endorser block.
        expected: u32,
        /// The byte length actually received.
        actual: usize,
    },

    /// A transaction's Blake2b-256 digest did not match its announced reference.
    #[error("transaction {index} hash mismatch: expected {expected}, got {actual}")]
    TransactionHashMismatch {
        /// The position of the transaction in the reference map.
        index: usize,
        /// The digest recorded in the endorser block.
        expected: Hash<32>,
        /// The digest computed over the received bytes.
        actual: Hash<32>,
    },

    /// The block bytes were not a valid single CBOR Dijkstra block wrapper.
    #[error("invalid Dijkstra block: {0}")]
    InvalidBlock(String),

    /// A transaction byte slice was not a single complete CBOR data item.
    #[error("invalid transaction at index {index}: {reason}")]
    InvalidTransaction {
        /// The position of the invalid transaction slice.
        index: usize,
        /// Why scanning the slice failed.
        reason: String,
    },

    /// The block body carried no Leios certificate.
    #[error("block body carries no Leios certificate")]
    MissingLeiosCertificate,

    /// The block body already carried transactions.
    #[error("block body already has transactions")]
    BlockHasTransactions,
}

fn invalid_block(error: impl std::fmt::Display) -> Error {
    Error::InvalidBlock(error.to_string())
}

fn skip_item(decoder: &mut minicbor::Decoder<'_>) -> Result<(), Error> {
    let start = decoder.position();
    let mut scanner = Scanner::default();
    match scanner.scan(&decoder.input()[start..]) {
        Ok(Some(len)) => {
            decoder.set_position(start + len);
            Ok(())
        }
        Ok(None) => Err(Error::InvalidBlock("unexpected end of CBOR input".into())),
        Err(err) => Err(Error::InvalidBlock(format!("invalid CBOR item: {err}"))),
    }
}

fn consume_break_if_indef(
    decoder: &mut minicbor::Decoder<'_>,
    len: Option<u64>,
) -> Result<(), Error> {
    if len.is_none() {
        if decoder.datatype().map_err(invalid_block)? != Type::Break {
            return Err(Error::InvalidBlock(
                "expected break at end of indefinite array".into(),
            ));
        }
        decoder.set_position(decoder.position() + 1);
    }
    Ok(())
}

/// Check raw endorser block bytes against the previous header's announcement.
///
/// Verifies that the byte length equals `eb_size`, that the Blake2b-256 digest
/// equals `eb_hash`, and that the bytes decode completely with no trailing data.
/// Returns the ordered transaction reference map.
pub fn check_endorser_block(
    announcement: &dijkstra::EbReferencesAnnouncement,
    bytes: &[u8],
) -> Result<dijkstra::EndorserBlock, Error> {
    if bytes.len() as u64 != u64::from(announcement.eb_size) {
        return Err(Error::EndorserBlockSizeMismatch {
            expected: announcement.eb_size,
            actual: bytes.len(),
        });
    }

    let actual_hash = Hasher::<256>::hash(bytes);
    if actual_hash != announcement.eb_hash {
        return Err(Error::EndorserBlockHashMismatch {
            expected: announcement.eb_hash,
            actual: actual_hash,
        });
    }

    let mut decoder = minicbor::Decoder::new(bytes);
    let eb: dijkstra::EndorserBlock = decoder
        .decode()
        .map_err(|err| Error::InvalidEndorserBlock(err.to_string()))?;

    if decoder.position() != bytes.len() {
        return Err(Error::InvalidEndorserBlock(
            "trailing bytes after endorser block".into(),
        ));
    }

    Ok(eb)
}

/// Check fetched `block_transaction` bytes, in order, against an endorser block's references.
///
/// Each reference digest is the Blake2b-256 hash of the entire `block_transaction`
/// CBOR encoding (body, witnesses, auxiliary data, and validity flag), not the
/// transaction id.
pub fn check_transactions<T: AsRef<[u8]>>(
    references: &dijkstra::EndorserBlock,
    transactions: &[T],
) -> Result<(), Error> {
    if transactions.len() != references.len() {
        return Err(Error::TransactionCountMismatch {
            expected: references.len(),
            actual: transactions.len(),
        });
    }

    for (index, ((expected_hash, expected_size), tx)) in
        references.iter().zip(transactions).enumerate()
    {
        let bytes = tx.as_ref();
        let len = bytes.len() as u64;

        if len != u64::from(*expected_size) {
            if references.iter().any(|(_, size)| u64::from(*size) == len) {
                let actual = Hasher::<256>::hash(bytes);
                if let Some((announced_index, _)) =
                    references.iter().enumerate().find(|(i, (hash, size))| {
                        *i != index && u64::from(*size) == len && *hash == actual
                    })
                {
                    return Err(Error::TransactionOutOfOrder {
                        index,
                        expected: *expected_hash,
                        actual,
                        announced_index,
                    });
                }
            }

            return Err(Error::TransactionSizeMismatch {
                index,
                expected: *expected_size,
                actual: bytes.len(),
            });
        }

        let actual = Hasher::<256>::hash(bytes);
        if actual != *expected_hash {
            if let Some((announced_index, _)) = references
                .iter()
                .enumerate()
                .find(|(i, (hash, _))| *i != index && *hash == actual)
            {
                return Err(Error::TransactionOutOfOrder {
                    index,
                    expected: *expected_hash,
                    actual,
                    announced_index,
                });
            }

            return Err(Error::TransactionHashMismatch {
                index,
                expected: *expected_hash,
                actual,
            });
        }
    }

    Ok(())
}

/// Splice checked `block_transaction` bytes into an empty certifying Dijkstra block.
///
/// Walks the original CBOR iteratively to locate the body's `transactions` item,
/// requires a Leios certificate and an empty transaction list, replaces only that
/// item with a definite-length array header followed by the transaction bytes,
/// and decodes the resulting block before returning it.
pub fn inline_transactions<T: AsRef<[u8]>>(
    block: &[u8],
    transactions: &[T],
) -> Result<Vec<u8>, Error> {
    let mut decoder = minicbor::Decoder::new(block);

    let wrapper_len = decoder.array().map_err(invalid_block)?;
    if wrapper_len.is_some() && wrapper_len != Some(2) {
        return Err(Error::InvalidBlock(format!(
            "expected block wrapper array of length 2, got {wrapper_len:?}"
        )));
    }

    let era = decoder.u16().map_err(invalid_block)?;
    if era != DIJKSTRA_BLOCK_TAG {
        return Err(Error::InvalidBlock(format!(
            "expected Dijkstra era tag {DIJKSTRA_BLOCK_TAG}, got {era}"
        )));
    }

    let block_len = decoder.array().map_err(invalid_block)?;
    if block_len.is_some() && block_len != Some(2) {
        return Err(Error::InvalidBlock(format!(
            "expected block array of length 2, got {block_len:?}"
        )));
    }

    skip_item(&mut decoder)?;

    let body_len = decoder.array().map_err(invalid_block)?;
    if body_len.is_some() && body_len != Some(3) {
        return Err(Error::InvalidBlock(format!(
            "expected block body array of length 3, got {body_len:?}"
        )));
    }

    let txs_start = decoder.position();
    let txs_len = decoder.array().map_err(invalid_block)?;
    let txs_is_empty = match txs_len {
        Some(0) => true,
        Some(_) => false,
        None => decoder.datatype().map_err(invalid_block)? == Type::Break,
    };
    decoder.set_position(txs_start);
    skip_item(&mut decoder)?;
    let txs_end = decoder.position();

    let has_leios_cert = !matches!(
        decoder.datatype().map_err(invalid_block)?,
        Type::Null | Type::Undefined
    );
    skip_item(&mut decoder)?;
    skip_item(&mut decoder)?;

    consume_break_if_indef(&mut decoder, body_len)?;
    consume_break_if_indef(&mut decoder, block_len)?;
    consume_break_if_indef(&mut decoder, wrapper_len)?;

    if decoder.position() != block.len() {
        return Err(Error::InvalidBlock("trailing bytes after block".into()));
    }

    if !has_leios_cert {
        return Err(Error::MissingLeiosCertificate);
    }

    if !txs_is_empty {
        return Err(Error::BlockHasTransactions);
    }

    for (index, tx) in transactions.iter().enumerate() {
        let bytes = tx.as_ref();
        let mut scanner = Scanner::default();
        match scanner.scan(bytes) {
            Ok(Some(len)) if len == bytes.len() => {}
            Ok(Some(_)) => {
                return Err(Error::InvalidTransaction {
                    index,
                    reason: "trailing bytes after transaction CBOR item".into(),
                });
            }
            Ok(None) => {
                return Err(Error::InvalidTransaction {
                    index,
                    reason: "truncated transaction CBOR item".into(),
                });
            }
            Err(err) => {
                return Err(Error::InvalidTransaction {
                    index,
                    reason: err.to_string(),
                });
            }
        }
    }

    let mut header = Vec::new();
    let mut encoder = minicbor::Encoder::new(&mut header);
    encoder
        .array(transactions.len() as u64)
        .expect("encoding to Vec is infallible");

    let tx_bytes_len: usize = transactions.iter().map(|tx| tx.as_ref().len()).sum();
    let mut out =
        Vec::with_capacity(txs_start + header.len() + tx_bytes_len + (block.len() - txs_end));
    out.extend_from_slice(&block[..txs_start]);
    out.extend_from_slice(&header);
    for tx in transactions {
        out.extend_from_slice(tx.as_ref());
    }
    out.extend_from_slice(&block[txs_end..]);

    let mut verify = minicbor::Decoder::new(&out);
    let (decoded_era, decoded): (u16, dijkstra::Block<'_>) =
        verify.decode().map_err(invalid_block)?;
    if decoded_era != DIJKSTRA_BLOCK_TAG {
        return Err(Error::InvalidBlock(format!(
            "expected Dijkstra era tag {DIJKSTRA_BLOCK_TAG}, got {decoded_era}"
        )));
    }
    if verify.position() != out.len() {
        return Err(Error::InvalidBlock(
            "trailing bytes after inlined block".into(),
        ));
    }
    if !matches!(decoded.block_body.leios_certificate, Nullable::Some(_)) {
        return Err(Error::MissingLeiosCertificate);
    }
    if decoded.block_body.transactions.len() != transactions.len() {
        return Err(Error::InvalidBlock(format!(
            "decoded {} transactions after inlining {}",
            decoded.block_body.transactions.len(),
            transactions.len()
        )));
    }

    Ok(out)
}

/// Return `true` when `block` carries a Leios certificate and no transactions.
///
/// That is the wire form received over node-to-node BlockFetch before the
/// certified endorser block's transactions are inlined.
pub fn is_empty_certified_block(block: &MultiEraBlock<'_>) -> bool {
    block.leios_certificate().is_some() && block.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::utils::KeyValuePairs;

    fn decode_hex_fixture(hex_str: &str) -> Vec<u8> {
        hex::decode(hex_str.trim()).expect("invalid hex fixture")
    }

    fn txs_range(block: &[u8]) -> (usize, usize) {
        let mut d = minicbor::Decoder::new(block);
        let _ = d.array().unwrap();
        let _ = d.u16().unwrap();
        let _ = d.array().unwrap();
        skip_item(&mut d).unwrap();
        let _ = d.array().unwrap();
        let start = d.position();
        skip_item(&mut d).unwrap();
        let end = d.position();
        (start, end)
    }

    fn extract_raw_txs(block: &[u8]) -> Vec<Vec<u8>> {
        let (start, end) = txs_range(block);
        let mut d = minicbor::Decoder::new(&block[start..end]);
        let count = d.array().unwrap().expect("definite transaction array");
        let mut txs = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let item_start = d.position();
            skip_item(&mut d).unwrap();
            let item_end = d.position();
            txs.push(block[start + item_start..start + item_end].to_vec());
        }
        txs
    }

    fn make_eb_and_announcement(txs: &[Vec<u8>]) -> (Vec<u8>, dijkstra::EbReferencesAnnouncement) {
        let pairs: Vec<(Hash<32>, u32)> = txs
            .iter()
            .map(|tx| (Hasher::<256>::hash(tx), tx.len() as u32))
            .collect();
        let eb = dijkstra::EndorserBlock(KeyValuePairs::Def(pairs));
        let eb_bytes = minicbor::to_vec(&eb).expect("to_vec is infallible");
        let announcement = dijkstra::EbReferencesAnnouncement {
            eb_hash: Hasher::<256>::hash(&eb_bytes),
            eb_size: eb_bytes.len() as u32,
        };
        (eb_bytes, announcement)
    }

    fn decode_leios_w42_capture() -> (dijkstra::EbReferencesAnnouncement, Vec<u8>, Vec<Vec<u8>>) {
        let req = include_bytes!("../../test_data/leios-rc-2026w42/fetch-block-request.cbor");
        let mut req_dec = minicbor::Decoder::new(req);
        assert_eq!(req_dec.array().unwrap(), Some(2));
        assert_eq!(req_dec.u8().unwrap(), 1);
        assert_eq!(req_dec.array().unwrap(), Some(2));
        let _slot = req_dec.u64().unwrap();
        let announced_hash: Hash<32> = Hash::from(req_dec.bytes().unwrap());

        let eb_msg = include_bytes!("../../test_data/leios-rc-2026w42/fetch-block.cbor");
        assert_eq!(&eb_msg[..2], &[0x82, 0x02]);
        let eb_bytes = eb_msg[2..].to_vec();
        let announcement = dijkstra::EbReferencesAnnouncement {
            eb_hash: announced_hash,
            eb_size: eb_bytes.len() as u32,
        };

        let txs_msg = include_bytes!("../../test_data/leios-rc-2026w42/fetch-block-txs.cbor");
        let mut txs_dec = minicbor::Decoder::new(txs_msg);
        assert_eq!(txs_dec.array().unwrap(), Some(2));
        assert_eq!(txs_dec.u8().unwrap(), 4);
        let count = txs_dec.array().unwrap().expect("definite tx list");
        let mut txs = Vec::with_capacity(count as usize);
        for _ in 0..count {
            assert_eq!(txs_dec.tag().unwrap(), minicbor::data::Tag::new(24));
            txs.push(txs_dec.bytes().unwrap().to_vec());
        }
        assert_eq!(txs_dec.position(), txs_msg.len());

        (announcement, eb_bytes, txs)
    }

    #[test]
    fn round_trip_inlines_dijkstra_rc_2026w45_23123_byte_for_byte() {
        let fixture = decode_hex_fixture(include_str!(
            "../../test_data/dijkstra-rc-2026w45-23123.block"
        ));
        let (start, end) = txs_range(&fixture);
        // Definite 13-element array header: 0x8d.
        assert_eq!(fixture[start], 0x8d);

        let raw_txs = extract_raw_txs(&fixture);
        assert_eq!(raw_txs.len(), 13);

        let (eb_bytes, announcement) = make_eb_and_announcement(&raw_txs);
        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();
        check_transactions(&references, &raw_txs).unwrap();

        let expected_block = MultiEraBlock::decode(&fixture).unwrap();
        let expected_tx_ids: Vec<_> = expected_block.txs().iter().map(|tx| tx.hash()).collect();

        for empty_list in [&[0x80][..], &[0x9f, 0xff][..]] {
            let mut emptied = Vec::with_capacity(fixture.len());
            emptied.extend_from_slice(&fixture[..start]);
            emptied.extend_from_slice(empty_list);
            emptied.extend_from_slice(&fixture[end..]);

            let inlined = inline_transactions(&emptied, &raw_txs).unwrap();
            assert_eq!(inlined, fixture);

            let decoded = MultiEraBlock::decode(&inlined).unwrap();
            let decoded_tx_ids: Vec<_> = decoded.txs().iter().map(|tx| tx.hash()).collect();
            assert_eq!(decoded_tx_ids, expected_tx_ids);
        }
    }

    #[test]
    fn leios_rc_2026w42_capture_passes_endorser_block_and_transaction_checks() {
        let (announcement, eb_bytes, txs) = decode_leios_w42_capture();
        assert_eq!(
            announcement.eb_hash.to_string(),
            "17c497727d273e8dbd0bc188752ef8a7334f5fac6dc077324424a5410cc77fc0"
        );
        assert_eq!(txs.len(), 67);

        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();
        assert_eq!(references.len(), 67);
        check_transactions(&references, &txs).unwrap();
    }

    #[test]
    fn dijkstra_17402_ebbody_passes_check_endorser_block() {
        let eb_bytes = decode_hex_fixture(include_str!("../../test_data/dijkstra-17402.ebbody"));
        let announcement = dijkstra::EbReferencesAnnouncement {
            eb_hash: "29694e6d204e586f170a1f4f75da3703cb86289d08e7eaea2def826a6dcd7e90"
                .parse()
                .unwrap(),
            eb_size: eb_bytes.len() as u32,
        };

        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();
        assert_eq!(references.len(), 244);
    }

    #[test]
    fn distinct_errors_for_corrupted_missing_and_swapped_inputs() {
        let fixture = decode_hex_fixture(include_str!(
            "../../test_data/dijkstra-rc-2026w45-23123.block"
        ));
        let raw_txs = extract_raw_txs(&fixture);
        let (eb_bytes, announcement) = make_eb_and_announcement(&raw_txs);
        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();

        let mut bad_eb = eb_bytes.clone();
        *bad_eb.last_mut().unwrap() ^= 0x01;
        let eb_err = check_endorser_block(&announcement, &bad_eb).unwrap_err();
        assert!(matches!(eb_err, Error::EndorserBlockHashMismatch { .. }));

        let mut bad_txs = raw_txs.clone();
        let last = bad_txs[0].len() - 1;
        bad_txs[0][last] ^= 0x01;
        let tx_err = check_transactions(&references, &bad_txs).unwrap_err();
        assert!(matches!(
            tx_err,
            Error::TransactionHashMismatch { index: 0, .. }
        ));

        let missing_err =
            check_transactions(&references, &raw_txs[..raw_txs.len() - 1]).unwrap_err();
        assert!(matches!(
            missing_err,
            Error::TransactionCountMismatch {
                expected: 13,
                actual: 12
            }
        ));

        // Same-size swap (tx 0 and tx 1 are both 660 bytes).
        assert_eq!(raw_txs[0].len(), raw_txs[1].len());
        let mut same_size_swapped = raw_txs.clone();
        same_size_swapped.swap(0, 1);
        let same_size_swap_err = check_transactions(&references, &same_size_swapped).unwrap_err();
        assert!(matches!(
            same_size_swap_err,
            Error::TransactionOutOfOrder {
                index: 0,
                announced_index: 1,
                ..
            }
        ));

        // Different-size swap (tx 4 is 660 bytes, tx 5 is 307 bytes).
        assert_ne!(raw_txs[4].len(), raw_txs[5].len());
        let mut diff_size_swapped = raw_txs.clone();
        diff_size_swapped.swap(4, 5);
        let diff_size_swap_err = check_transactions(&references, &diff_size_swapped).unwrap_err();
        assert!(matches!(
            diff_size_swap_err,
            Error::TransactionOutOfOrder {
                index: 4,
                announced_index: 5,
                ..
            }
        ));

        let discriminants = [
            std::mem::discriminant(&eb_err),
            std::mem::discriminant(&tx_err),
            std::mem::discriminant(&missing_err),
            std::mem::discriminant(&same_size_swap_err),
        ];
        for i in 0..discriminants.len() {
            for j in (i + 1)..discriminants.len() {
                assert_ne!(discriminants[i], discriminants[j]);
            }
        }
    }

    #[test]
    fn checks_the_final_transaction_hash() {
        let fixture = decode_hex_fixture(include_str!(
            "../../test_data/dijkstra-rc-2026w45-23123.block"
        ));
        let mut raw_txs = extract_raw_txs(&fixture);
        let (eb_bytes, announcement) = make_eb_and_announcement(&raw_txs);
        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();
        let index = raw_txs.len() - 1;
        *raw_txs[index].last_mut().unwrap() ^= 0x01;

        assert!(matches!(
            check_transactions(&references, &raw_txs),
            Err(Error::TransactionHashMismatch { index: actual, .. }) if actual == index
        ));
    }

    #[test]
    fn inline_refuses_complete_cbor_that_is_not_a_transaction() {
        let empty_cert = decode_hex_fixture(include_str!("../../test_data/dijkstra8.block"));

        assert!(matches!(
            inline_transactions(&empty_cert, &[&[0x00][..]]),
            Err(Error::InvalidBlock(_))
        ));
    }

    #[test]
    fn size_trailing_and_invalid_tx_errors() {
        let fixture = decode_hex_fixture(include_str!(
            "../../test_data/dijkstra-rc-2026w45-23123.block"
        ));
        let raw_txs = extract_raw_txs(&fixture);
        let (eb_bytes, announcement) = make_eb_and_announcement(&raw_txs);
        let references = check_endorser_block(&announcement, &eb_bytes).unwrap();

        let mut short_eb = eb_bytes.clone();
        short_eb.pop();
        assert!(matches!(
            check_endorser_block(&announcement, &short_eb),
            Err(Error::EndorserBlockSizeMismatch { .. })
        ));

        let mut trailing_eb = eb_bytes.clone();
        trailing_eb.push(0x00);
        let trailing_announcement = dijkstra::EbReferencesAnnouncement {
            eb_hash: Hasher::<256>::hash(&trailing_eb),
            eb_size: trailing_eb.len() as u32,
        };
        assert!(matches!(
            check_endorser_block(&trailing_announcement, &trailing_eb),
            Err(Error::InvalidEndorserBlock(_))
        ));

        let mut wrong_size_txs = raw_txs.clone();
        wrong_size_txs[0].push(0x00);
        assert!(matches!(
            check_transactions(&references, &wrong_size_txs),
            Err(Error::TransactionSizeMismatch { index: 0, .. })
        ));

        let empty_cert = decode_hex_fixture(include_str!("../../test_data/dijkstra8.block"));
        assert!(matches!(
            inline_transactions(&empty_cert, &[&[0x81][..]]),
            Err(Error::InvalidTransaction { index: 0, .. })
        ));
    }

    #[test]
    fn inline_refuses_uncertified_non_empty_and_non_dijkstra_blocks() {
        let dijkstra1 = decode_hex_fixture(include_str!("../../test_data/dijkstra1.block"));
        assert!(matches!(
            inline_transactions(&dijkstra1, &[] as &[&[u8]]),
            Err(Error::MissingLeiosCertificate)
        ));

        let dijkstra6 = decode_hex_fixture(include_str!("../../test_data/dijkstra6.block"));
        assert!(matches!(
            inline_transactions(&dijkstra6, &[] as &[&[u8]]),
            Err(Error::MissingLeiosCertificate)
        ));

        let inlined = decode_hex_fixture(include_str!(
            "../../test_data/dijkstra-rc-2026w45-23123.block"
        ));
        assert!(matches!(
            inline_transactions(&inlined, &[] as &[&[u8]]),
            Err(Error::BlockHasTransactions)
        ));

        let conway = decode_hex_fixture(include_str!("../../test_data/conway1.block"));
        assert!(matches!(
            inline_transactions(&conway, &[] as &[&[u8]]),
            Err(Error::InvalidBlock(_))
        ));
    }

    #[test]
    fn tells_empty_certified_blocks_apart_from_inlined_and_plain_blocks() {
        for empty_certified in [
            include_str!("../../test_data/dijkstra8.block"),
            include_str!("../../test_data/dijkstra9.block"),
        ] {
            let bytes = decode_hex_fixture(empty_certified);
            let block = MultiEraBlock::decode(&bytes).unwrap();
            assert!(is_empty_certified_block(&block));
        }

        for not_empty_certified in [
            include_str!("../../test_data/dijkstra-rc-2026w45-23123.block"),
            include_str!("../../test_data/dijkstra6.block"),
            include_str!("../../test_data/dijkstra1.block"),
            include_str!("../../test_data/conway1.block"),
        ] {
            let bytes = decode_hex_fixture(not_empty_certified);
            let block = MultiEraBlock::decode(&bytes).unwrap();
            assert!(!is_empty_certified_block(&block));
        }
    }
}
