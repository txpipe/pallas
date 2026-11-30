//! `MultiEraTx::decode_for_era_strict` and `MultiEraTx::decode_strict` refuse
//! a transaction body that holds a key its era does not define, or a key
//! twice, as the ledger's body decoder does. `decode_for_era` and `decode`
//! still accept both.

use pallas_traverse::{Era, MultiEraBlock, MultiEraTx};

// Body entries, as in the issue's reproduction.
const INPUTS: &str = "0081825820000000000000000000000000000000000000000000000000000000000000000000";
const OUTPUTS: &str =
    "018182581d61000000000000000000000000000000000000000000000000000000001a000f4240";
const FEE: &str = "021a000249f0";
const TTL_1000: &str = "031903e8";
const TTL_2000: &str = "031907d0";
const KEY_99: &str = "186300";

// Entries for keys that only some eras define.
const UPDATE: &str = "0682a000"; // 6: [{}, 0], dropped in Conway
const VALIDITY_START: &str = "0800"; // 8: from Allegra
const MINT: &str = "09a0"; // 9: from Mary
const SCRIPT_DATA_HASH: &str =
    "0b58200000000000000000000000000000000000000000000000000000000000000000"; // 11: from Alonzo
const REFERENCE_INPUTS: &str =
    "1281825820000000000000000000000000000000000000000000000000000000000000000000"; // 18: from Babbage
const DONATION: &str = "1601"; // 22: from Conway

const SHELLEY_BASED: [Era; 6] = [
    Era::Shelley,
    Era::Allegra,
    Era::Mary,
    Era::Alonzo,
    Era::Babbage,
    Era::Conway,
];

/// A definite-length body map holding `entries`.
fn body(entries: &[&str]) -> Vec<u8> {
    let mut hex_body = format!("{:02x}", 0xa0 + entries.len());
    for entry in entries {
        hex_body.push_str(entry);
    }
    hex::decode(hex_body).unwrap()
}

/// An indefinite-length body map holding `entries`.
fn indefinite_body(entries: &[&str]) -> Vec<u8> {
    let mut hex_body = String::from("bf");
    for entry in entries {
        hex_body.push_str(entry);
    }
    hex_body.push_str("ff");
    hex::decode(hex_body).unwrap()
}

/// A whole transaction: `[body, {}, true, null]`.
fn tx(body: Vec<u8>) -> Vec<u8> {
    let mut tx = vec![0x84];
    tx.extend_from_slice(&body);
    tx.extend_from_slice(&[0xa0, 0xf5, 0xf6]);
    tx
}

fn base_entries() -> Vec<&'static str> {
    vec![INPUTS, OUTPUTS, FEE, TTL_1000]
}

fn with(extra: &'static str) -> Vec<u8> {
    let mut entries = base_entries();
    entries.push(extra);
    tx(body(&entries))
}

fn assert_refused(era: Era, cbor: &[u8], message: &str) {
    match MultiEraTx::decode_for_era_strict(era, cbor) {
        Ok(_) => panic!("{era}: expected \"{message}\", but the body was accepted"),
        Err(err) => assert!(
            err.to_string().contains(message),
            "{era}: expected \"{message}\", got \"{err}\"",
        ),
    }
}

fn assert_accepted(era: Era, cbor: &[u8]) {
    if let Err(err) = MultiEraTx::decode_for_era_strict(era, cbor) {
        panic!("{era}: expected the body to be accepted, got \"{err}\"");
    }
}

#[test]
fn a_well_formed_body_decodes_strictly_in_every_era() {
    let cbor = tx(body(&base_entries()));

    for era in SHELLEY_BASED {
        let tx = MultiEraTx::decode_for_era_strict(era, &cbor)
            .unwrap_or_else(|err| panic!("{era}: {err}"));
        assert_eq!(tx.ttl(), Some(1000), "{era}");
    }
}

#[test]
fn a_repeated_key_is_refused_in_every_era() {
    let cbor = with(TTL_2000);

    for era in SHELLEY_BASED {
        assert_refused(era, &cbor, "repeated transaction body key 3");

        // The lenient decoder is unchanged: it keeps the later value.
        let lenient = MultiEraTx::decode_for_era(era, &cbor).unwrap();
        assert_eq!(lenient.ttl(), Some(2000), "{era}");
    }
}

#[test]
fn an_unknown_key_is_refused_in_every_era() {
    let cbor = with(KEY_99);

    for era in SHELLEY_BASED {
        assert_refused(era, &cbor, "unknown transaction body key 99");

        // The lenient decoder is unchanged: it skips the key.
        let lenient = MultiEraTx::decode_for_era(era, &cbor).unwrap();
        assert_eq!(lenient.ttl(), Some(1000), "{era}");
    }
}

#[test]
fn each_era_allows_only_its_own_keys() {
    let cases: [(&'static str, u64, &[Era], &[Era]); 6] = [
        (
            UPDATE,
            6,
            &[
                Era::Shelley,
                Era::Allegra,
                Era::Mary,
                Era::Alonzo,
                Era::Babbage,
            ],
            &[Era::Conway],
        ),
        (
            VALIDITY_START,
            8,
            &[
                Era::Allegra,
                Era::Mary,
                Era::Alonzo,
                Era::Babbage,
                Era::Conway,
            ],
            &[Era::Shelley],
        ),
        (
            MINT,
            9,
            &[Era::Mary, Era::Alonzo, Era::Babbage, Era::Conway],
            &[Era::Shelley, Era::Allegra],
        ),
        (
            SCRIPT_DATA_HASH,
            11,
            &[Era::Alonzo, Era::Babbage, Era::Conway],
            &[Era::Shelley, Era::Allegra, Era::Mary],
        ),
        (
            REFERENCE_INPUTS,
            18,
            &[Era::Babbage, Era::Conway],
            &[Era::Shelley, Era::Allegra, Era::Mary, Era::Alonzo],
        ),
        (
            DONATION,
            22,
            &[Era::Conway],
            &[
                Era::Shelley,
                Era::Allegra,
                Era::Mary,
                Era::Alonzo,
                Era::Babbage,
            ],
        ),
    ];

    for (entry, key, accepted, refused) in cases {
        let cbor = with(entry);
        for era in accepted {
            assert_accepted(*era, &cbor);
        }
        for era in refused {
            assert_refused(*era, &cbor, &format!("unknown transaction body key {key}"));
        }
    }
}

#[test]
fn an_indefinite_body_map_is_checked_too() {
    let mut entries = base_entries();
    assert_accepted(Era::Conway, &tx(indefinite_body(&entries)));

    entries.push(TTL_2000);
    assert_refused(
        Era::Conway,
        &tx(indefinite_body(&entries)),
        "repeated transaction body key 3",
    );
}

#[test]
fn decode_strict_tries_each_era_with_its_own_keys() {
    // Conway dropped key 6, so the lenient decoder reads this Babbage body as
    // Conway, skipping the key. The strict one decodes it as Babbage.
    let with_update = with(UPDATE);
    assert_eq!(MultiEraTx::decode(&with_update).unwrap().era(), Era::Conway);
    assert_eq!(
        MultiEraTx::decode_strict(&with_update).unwrap().era(),
        Era::Babbage,
    );

    let well_formed = tx(body(&base_entries()));
    assert_eq!(
        MultiEraTx::decode_strict(&well_formed).unwrap().era(),
        Era::Conway,
    );
}

#[test]
fn decode_strict_names_the_offending_key() {
    for (extra, message) in [
        (KEY_99, "unknown transaction body key 99"),
        (TTL_2000, "repeated transaction body key 3"),
    ] {
        let cbor = with(extra);
        assert!(
            MultiEraTx::decode(&cbor).is_ok(),
            "lenient decoding is unchanged"
        );
        match MultiEraTx::decode_strict(&cbor) {
            Ok(tx) => panic!("expected \"{message}\", decoded as {}", tx.era()),
            Err(err) => assert!(
                err.to_string().contains(message),
                "expected \"{message}\", got \"{err}\"",
            ),
        }
    }
}

#[test]
fn a_byron_tx_decodes_strictly() {
    let cbor = hex::decode(include_str!("../../test_data/byron1.tx")).unwrap();

    let tx = MultiEraTx::decode_for_era_strict(Era::Byron, &cbor).unwrap();
    assert_eq!(tx.era(), Era::Byron);
    assert_eq!(MultiEraTx::decode_strict(&cbor).unwrap().era(), Era::Byron);
}

/// Every transaction in the block fixtures was accepted on chain, so the
/// strict decoder must take each of them, in the era of its block.
///
/// `preview-4821137.block` holds metadata nested 16,053 deep, which debug
/// builds need a larger stack for, as in `deep_metadata.rs`.
#[test]
fn every_tx_in_the_block_fixtures_decodes_strictly() {
    const STACK: usize = if cfg!(debug_assertions) {
        16 << 20
    } else {
        2 << 20
    };

    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(replay_block_fixtures)
        .unwrap()
        .join()
        .unwrap();
}

fn replay_block_fixtures() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../test_data");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "block"))
        .collect();
    paths.sort();

    let mut checked: Vec<(Era, usize)> = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let cbor = hex::decode(std::fs::read_to_string(&path).unwrap().trim()).unwrap();
        // Fixtures that are not blocks of an era this build decodes, such as
        // the genesis file or Dijkstra blocks without `unstable`.
        let Ok(block) = MultiEraBlock::decode(&cbor) else {
            continue;
        };

        let era = block.era();
        for tx in block.txs() {
            #[cfg(feature = "unstable")]
            if matches!(tx, MultiEraTx::DijkstraSub(..)) {
                continue;
            }
            let encoded = tx.encode();
            let strict = MultiEraTx::decode_for_era_strict(era, &encoded)
                .unwrap_or_else(|err| panic!("{name}: tx {}: {err}", tx.hash()));
            assert_eq!(strict.hash(), tx.hash(), "{name}");

            match checked.iter_mut().find(|(e, _)| *e == era) {
                Some((_, count)) => *count += 1,
                None => checked.push((era, 1)),
            }
        }
    }

    for era in SHELLEY_BASED {
        let count = checked
            .iter()
            .find(|(e, _)| *e == era)
            .map_or(0, |(_, n)| *n);
        assert!(count > 0, "no {era} transaction in the block fixtures");
    }
}
