//! The ledger reads sums such as certificates, credentials, DReps, voters,
//! governance actions, datum options, scripts and relays with
//! `decodeRecordSum`, and records such as a value's coin and assets, a
//! rational or a protocol version with `decodeRecordNamed`: each takes a
//! definite or an indefinite-length array. These tests build one Conway
//! transaction with every such array definite and its twin with every one
//! indefinite (rationals also as a negative pair to reduce), and check that
//! both decode alone and inside a block to the same values, keep their bytes
//! and hash them as written.

use pallas_codec::minicbor::{self, Decoder};
use pallas_crypto::hash::{Hash, Hasher};
use pallas_primitives::conway::{DatumOption, ScriptRef};
use pallas_traverse::{Era, MultiEraBlock, MultiEraOutput, MultiEraTx, OriginalHash};

/// An array of `items`, definite or indefinite.
fn array(indefinite: bool, items: &[&str]) -> String {
    if indefinite {
        format!("9f{}ff", items.concat())
    } else {
        format!("{:02x}{}", 0x80 + items.len(), items.concat())
    }
}

/// A byte string holding `hex`.
fn bytes(hex: &str) -> String {
    let len = hex.len() / 2;
    assert!(len < 256);
    if len < 24 {
        format!("{:02x}{hex}", 0x40 + len)
    } else {
        format!("58{len:02x}{hex}")
    }
}

fn hash28(byte: &str) -> String {
    bytes(&byte.repeat(28))
}

fn hash32(byte: &str) -> String {
    bytes(&byte.repeat(32))
}

const DATUM: &str = "d8799f01ff";

struct Parts {
    tx: Vec<u8>,
    body: Vec<u8>,
    output: Vec<u8>,
    native_ref: Vec<u8>,
    native_witness: Vec<u8>,
}

/// A Conway transaction whose arrays are all definite or all indefinite.
fn transaction(indefinite: bool) -> Parts {
    let a = |items: &[&str]| array(indefinite, items);
    let credential = a(&["00", &hash28("22")]);
    let account = bytes(&format!("e0{}", "77".repeat(28)));
    let anchor = format!("8263616263{}", hash32("55"));
    let action_id = format!("82{}00", hash32("66"));

    let native_ref = a(&["05", "00"]);
    let script_ref = bytes(&a(&["00", &native_ref]));
    let value = a(&["1a000f4240", &format!("a1{}a1416101", hash28("99"))]);
    let output = format!(
        "a4 00{} 01{value} 02{} 03d818{script_ref}",
        bytes(&format!("61{}", "11".repeat(28))),
        a(&["01", &format!("d818{}", bytes(DATUM))]),
    )
    .replace(' ', "");
    let legacy_output = format!("82{}1a000f4240", bytes(&format!("61{}", "12".repeat(28))));

    let margin = if indefinite {
        "d81e9f2029ff"
    } else {
        "d81e82010a"
    };
    let relay = a(&["00", "190bb9", "44c0a80001", "f6"]);
    let certificates = [
        a(&["07", &credential, "1a001e8480"]),
        a(&[
            "03",
            &hash28("33"),
            &hash32("44"),
            "1a05f5e100",
            "1a0000c350",
            margin,
            &account,
            &format!("d9010281{}", hash28("33")),
            &format!("81{relay}"),
            "f6",
        ]),
        a(&["09", &credential, &a(&["02"])]),
        a(&["10", &credential, "1a01c9c380", &anchor]),
    ]
    .concat();

    let voter = a(&["04", &hash28("33")]);
    let votes = format!("a1{voter}a1{action_id}8201f6");
    let hard_fork = a(&["01", "f6", &a(&["0a", "00"])]);
    let proposal = format!("84 1b000000174876e800 {account} {hard_fork} {anchor}").replace(' ', "");

    let body = format!(
        "a6 00d9010281{input} 0182{output}{legacy_output} 021a0002a2ac 0484{certificates} 13{votes} 1481{proposal}",
        input = "82".to_string() + &hash32("01") + "00",
    )
    .replace(' ', "");

    let native_witness = a(&["04", "00"]);
    let witnesses = format!("a1 01 81{native_witness}").replace(' ', "");
    let tx = format!("84{body}{witnesses}f5f6");

    let hex = |s: &str| hex::decode(s).expect("valid hex");
    Parts {
        tx: hex(&tx),
        body: hex(&body),
        output: hex(&output),
        native_ref: hex(&native_ref),
        native_witness: hex(&native_witness),
    }
}

fn script_hash(cbor: &[u8]) -> Hash<28> {
    Hasher::<224>::hash_tagged(cbor, 0)
}

/// Checks a decoded transaction against what was written, and returns what
/// both twins must agree on.
fn check(tx: &MultiEraTx, parts: &Parts) -> String {
    assert_eq!(
        tx.hash(),
        Hasher::<256>::hash(&parts.body),
        "hashed as written"
    );

    let outputs = tx.outputs();
    assert_eq!(outputs.len(), 2);
    let output = &outputs[0];
    assert_eq!(output.encode(), parts.output, "the output keeps its bytes");
    assert_eq!(output.value().coin(), 1_000_000);
    assert_eq!(output.value().assets().len(), 1);
    match output.datum() {
        Some(DatumOption::Data(data)) => assert_eq!(hex::encode(data.0.raw_cbor()), DATUM),
        other => panic!("expected an inline datum, got {other:?}"),
    }
    let script = output.multi_era_script_ref().expect("a reference script");
    assert_eq!(script.hash(), script_hash(&parts.native_ref));
    match script.as_conway() {
        Some(ScriptRef::NativeScript(native)) => {
            assert_eq!(native.raw_cbor(), parts.native_ref);
            assert_eq!(native.original_hash(), script_hash(&parts.native_ref));
        }
        other => panic!("expected a native reference script, got {other:?}"),
    }

    let scripts = tx.multi_era_native_scripts();
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].hash(), script_hash(&parts.native_witness));

    let conway = tx.as_conway().expect("a Conway transaction");
    let body = &conway.transaction_body;
    assert_eq!(tx.certs().len(), 4);
    assert_eq!(tx.gov_proposals().len(), 1);
    format!(
        "{:?} {:?} {:?}",
        body.certificates, body.voting_procedures, body.proposal_procedures
    )
}

#[test]
fn a_transaction_decodes_with_either_array_length() {
    let definite = transaction(false);
    let indefinite = transaction(true);
    assert_ne!(definite.tx, indefinite.tx);

    let a = MultiEraTx::decode(&definite.tx).expect("the definite twin decodes");
    let b = MultiEraTx::decode(&indefinite.tx).expect("the indefinite twin decodes");
    assert_eq!(check(&a, &definite), check(&b, &indefinite));

    // The values decoded agree: a negative pair is reduced to the same margin.
    let margin = |tx: &MultiEraTx| match tx.certs()[1].as_conway() {
        Some(pallas_primitives::conway::Certificate::PoolRegistration { margin, .. }) => {
            (margin.numerator, margin.denominator)
        }
        other => panic!("expected a pool registration, got {other:?}"),
    };
    assert_eq!(margin(&a), (1, 10));
    assert_eq!(margin(&b), (1, 10));

    // Encoding the transaction gives back the bytes it was decoded from.
    assert_eq!(b.encode(), indefinite.tx);
}

#[test]
fn a_stored_output_decodes_again() {
    // Dolos stores an output by its bytes and decodes it again by era.
    for parts in [transaction(false), transaction(true)] {
        let output = MultiEraOutput::decode(Era::Conway, &parts.output).expect("decodes");
        assert_eq!(output.encode(), parts.output);
    }
}

/// A Conway block holding only `tx`, under a header whose protocol version
/// is written in the same array length.
fn block(indefinite: bool, parts: &Parts) -> (Vec<u8>, Vec<u8>) {
    let header_body = format!(
        "8a 1a0001e240 1a05f5e100 {prev} {vkey} {vkey} 82{proof}{proof} 1901f4 {body_hash} 84{vkey}0000{sig} {version}",
        prev = hash32("aa"),
        vkey = hash32("bb"),
        proof = bytes(&"cc".repeat(64)),
        body_hash = hash32("dd"),
        sig = bytes(&"ee".repeat(64)),
        version = array(indefinite, &["0a", "00"]),
    )
    .replace(' ', "");
    let header = format!("82{header_body}{}", bytes(&"ff".repeat(64)));
    let header = hex::decode(header).unwrap();

    let mut d = Decoder::new(&parts.tx);
    d.array().unwrap();
    d.skip().unwrap();
    let start = d.position();
    d.skip().unwrap();
    let witnesses = &parts.tx[start..d.position()];

    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(2).unwrap().u16(7).unwrap().array(5).unwrap();
    e.writer_mut().extend_from_slice(&header);
    e.array(1).unwrap();
    e.writer_mut().extend_from_slice(&parts.body);
    e.array(1).unwrap();
    e.writer_mut().extend_from_slice(witnesses);
    e.map(0).unwrap().array(0).unwrap();
    (e.into_writer(), header)
}

#[test]
fn a_block_decodes_with_either_array_length() {
    let mut agreed = Vec::new();
    for indefinite in [false, true] {
        let parts = transaction(indefinite);
        let (cbor, header) = block(indefinite, &parts);
        let block = MultiEraBlock::decode(&cbor).expect("the block decodes");
        assert_eq!(
            block.hash(),
            Hasher::<256>::hash(&header),
            "hashed as written"
        );
        let header = block.header();
        let header = header.as_babbage().expect("a Babbage-shaped header");
        assert_eq!(header.header_body.protocol_version, (10, 0));
        assert_eq!(block.number(), 123_456);
        let txs = block.txs();
        assert_eq!(txs.len(), 1);
        agreed.push(check(&txs[0], &parts));
    }
    assert_eq!(agreed[0], agreed[1]);
}
