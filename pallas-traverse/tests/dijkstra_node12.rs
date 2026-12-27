#![cfg(feature = "dijkstra")]

use pallas_codec::minicbor::{self, Decoder};
use pallas_crypto::hash::Hasher;
use pallas_primitives::dijkstra;
use pallas_traverse::{Era, MultiEraBlock, MultiEraHeader, MultiEraTx};

const ADDR_UTXO1: &str = "addr_test1vpl2uszgmw7ncmlf762rta58epqhys99tzr5a2t85r25v2q86q3d5";
const ADDR_UTXO2: &str = "addr_test1vzdnka40jfhq726wyyf6wcqlujekc26406khwfwc5me03rc9p6y5z";
const PAYMENT_TX_HASH: &str = "ef3dad13b1a39363b32a2644287d2063b694a26805fc184feb36e5fd1bcee3b3";
const SUBTX_TOP_HASH: &str = "365b427b4ae449936d6b0e40f471302fee837156d558b8cc88e183ff23c2fe3d";
const SUBTX_HASH: &str = "d8f0373a5985a78f319d87e5c4844a9cc6dd65f0c0bccd8d418fed16609fa6eb";
const GUARD_KEY_HASH: &str = "7eae4048dbbd3c6fe9f69435f687c8417240a558874ea967a0d54628";

fn decode_fixture(hex_str: &str) -> Vec<u8> {
    hex::decode(hex_str).expect("valid fixture hex")
}

/// Returns the raw CBOR byte slice of each transaction in a Dijkstra block.
fn slice_block_transactions(block_cbor: &[u8]) -> Vec<&[u8]> {
    let mut decoder = Decoder::new(block_cbor);
    assert_eq!(decoder.array().unwrap(), Some(2));
    assert_eq!(decoder.u16().unwrap(), 8);
    assert_eq!(decoder.array().unwrap(), Some(2));
    // Skip header
    decoder.skip().unwrap();
    // Enter block_body = [transactions, leios_certificate, peras_certificate]
    decoder.array().unwrap();

    let mut txs = Vec::new();
    match decoder.array().unwrap() {
        Some(count) => {
            for _ in 0..count {
                let start = decoder.position();
                decoder.skip().unwrap();
                let end = decoder.position();
                txs.push(&block_cbor[start..end]);
            }
        }
        None => {
            while decoder.datatype().unwrap() != minicbor::data::Type::Break {
                let start = decoder.position();
                decoder.skip().unwrap();
                let end = decoder.position();
                txs.push(&block_cbor[start..end]);
            }
        }
    }
    txs
}

fn slice_single_sub_transaction(tx_cbor: &[u8]) -> &[u8] {
    let mut decoder = Decoder::new(tx_cbor);
    decoder.array().unwrap();
    let body_fields = decoder
        .map()
        .unwrap()
        .expect("definite node transaction body");

    for _ in 0..body_fields {
        if decoder.u32().unwrap() == 23 {
            assert_eq!(decoder.array().unwrap(), Some(1));
            let start = decoder.position();
            decoder.skip().unwrap();
            return &tx_cbor[start..decoder.position()];
        }
        decoder.skip().unwrap();
    }

    panic!("node transaction must carry one sub-transaction at body key 23");
}

fn assert_tx_matches_raw_and_roundtrips(tx: &MultiEraTx<'_>, raw_tx: &[u8], expected_hash: &str) {
    assert_eq!(tx.era(), Era::Dijkstra);
    assert!(tx.is_valid());
    assert_eq!(tx.hash().to_string(), expected_hash);

    let encoded = tx.encode();
    assert_eq!(
        encoded.as_slice(),
        raw_tx,
        "tx re-encoding differs from raw block bytes"
    );

    let redecoded = MultiEraTx::decode(&encoded).expect("decode re-encoded tx");
    assert_eq!(redecoded.era(), Era::Dijkstra);
    assert_eq!(redecoded.hash().to_string(), expected_hash);
    assert_eq!(redecoded.encode().as_slice(), raw_tx);

    let redecoded_for_era =
        MultiEraTx::decode_for_era(Era::Dijkstra, &encoded).expect("decode_for_era re-encoded tx");
    assert_eq!(redecoded_for_era.era(), Era::Dijkstra);
    assert_eq!(redecoded_for_era.hash().to_string(), expected_hash);
    assert_eq!(redecoded_for_era.encode().as_slice(), raw_tx);
}

#[test]
fn node12_dijkstra_blocks_decode_and_match_header_hashes() {
    let cases = [
        (
            "dijkstra-node12-empty.block",
            include_str!("../../test_data/dijkstra-node12-empty.block"),
            59u64,
            1u64,
            "ef1f7af884c9c9f56bd128758b4183f4f47c00b559957e1c9bb407f3e1ab53ff",
            0usize,
        ),
        (
            "dijkstra-node12-payment.block",
            include_str!("../../test_data/dijkstra-node12-payment.block"),
            116,
            30,
            "d299d0efd16fc5fa11ffb53dee6b44b5b71bc0009db84c24d9b871ca19f9aff0",
            1,
        ),
        (
            "dijkstra-node12-subtx.block",
            include_str!("../../test_data/dijkstra-node12-subtx.block"),
            189,
            64,
            "2cc49b62ff5b0539952b403e9e88e3bca8e9d8a94f7e0ced71186bfc031da86e",
            1,
        ),
    ];

    for (name, hex_str, expected_slot, expected_number, expected_hash, expected_txs) in cases {
        let cbor = decode_fixture(hex_str);
        let block = MultiEraBlock::decode(&cbor).expect("decode node 12.0.1 block");

        assert_eq!(block.era(), Era::Dijkstra, "{name}");
        assert!(block.as_dijkstra().is_some(), "{name}");
        assert_eq!(block.slot(), expected_slot, "{name}");
        assert_eq!(block.number(), expected_number, "{name}");
        assert_eq!(block.hash().to_string(), expected_hash, "{name}");
        assert_eq!(block.header().hash().to_string(), expected_hash, "{name}");
        assert_eq!(block.tx_count(), expected_txs, "{name}");

        let block_header = block.header();
        let version_info = block_header
            .header_version_info()
            .expect("dijkstra header version info");
        assert_eq!(version_info.highest_supported_major_version, 12, "{name}");
        assert_eq!(version_info.self_reported_software_tag, 786_704, "{name}");

        let header = MultiEraHeader::decode_from_block(&cbor).expect("decode_from_block");
        assert_eq!(header.era(), block_header.era(), "{name}");
        assert_eq!(header.cbor(), block_header.cbor(), "{name}");
        assert_eq!(header.slot(), block_header.slot(), "{name}");
        assert_eq!(header.number(), block_header.number(), "{name}");
        assert_eq!(header.hash(), block_header.hash(), "{name}");

        let inner = block.as_dijkstra().unwrap();
        let body_bytes = minicbor::to_vec(&inner.block_body).expect("encode block body");
        assert_eq!(
            body_bytes.len() as u64,
            inner.header.header_body.block_body_size,
            "{name}: body size"
        );
        assert_eq!(
            Hasher::<256>::hash(&body_bytes),
            inner.header.header_body.block_body_hash,
            "{name}: body hash"
        );
    }
}

#[test]
fn node12_dijkstra_transactions_decode_and_roundtrip() {
    // Plain payment block
    let payment_cbor = decode_fixture(include_str!(
        "../../test_data/dijkstra-node12-payment.block"
    ));
    let payment_block = MultiEraBlock::decode(&payment_cbor).expect("decode payment block");
    let payment_raw_txs = slice_block_transactions(&payment_cbor);
    let payment_txs = payment_block.txs();
    assert_eq!(payment_block.tx_count(), 1);
    assert_eq!(payment_txs.len(), 1);
    assert_eq!(payment_raw_txs.len(), 1);

    let pay_tx = &payment_txs[0];
    assert_tx_matches_raw_and_roundtrips(pay_tx, payment_raw_txs[0], PAYMENT_TX_HASH);
    assert_eq!(pay_tx.fee(), Some(200_000));

    let pay_inputs = pay_tx.inputs();
    assert_eq!(pay_inputs.len(), 1);
    assert_eq!(
        pay_inputs[0].hash().to_string(),
        "f64f85454c3aafb73e5ef0ccc0aa1ad77a0dee8ba69801ab0c9f6a9c6c3516a2"
    );
    assert_eq!(pay_inputs[0].index(), 0);

    let pay_outputs = pay_tx.outputs();
    assert_eq!(pay_outputs.len(), 2);
    assert_eq!(
        pay_outputs[0].address().unwrap().to_bech32().unwrap(),
        ADDR_UTXO2
    );
    assert_eq!(pay_outputs[0].value().coin(), 10_000_000);
    assert_eq!(
        pay_outputs[1].address().unwrap().to_bech32().unwrap(),
        ADDR_UTXO1
    );
    assert_eq!(pay_outputs[1].value().coin(), 224_989_800_000);

    // Sub-transaction + native guard block
    let subtx_cbor = decode_fixture(include_str!("../../test_data/dijkstra-node12-subtx.block"));
    let subtx_block = MultiEraBlock::decode(&subtx_cbor).expect("decode subtx block");
    let subtx_raw_txs = slice_block_transactions(&subtx_cbor);
    let subtx_txs = subtx_block.txs();
    assert_eq!(subtx_block.tx_count(), 1);
    assert_eq!(subtx_txs.len(), 1);
    assert_eq!(subtx_raw_txs.len(), 1);

    let top_tx = &subtx_txs[0];
    assert_tx_matches_raw_and_roundtrips(top_tx, subtx_raw_txs[0], SUBTX_TOP_HASH);
    assert_eq!(top_tx.fee(), Some(300_000));

    let top_inputs = top_tx.inputs();
    assert_eq!(top_inputs.len(), 1);
    assert_eq!(top_inputs[0].hash().to_string(), PAYMENT_TX_HASH);
    assert_eq!(top_inputs[0].index(), 1);

    let top_outputs = top_tx.outputs();
    assert_eq!(top_outputs.len(), 1);
    assert_eq!(
        top_outputs[0].address().unwrap().to_bech32().unwrap(),
        ADDR_UTXO1
    );
    assert_eq!(top_outputs[0].value().coin(), 224_989_500_000);

    let sub_txs = top_tx.sub_transactions();
    assert_eq!(sub_txs.len(), 1);
    let sub = &sub_txs[0];
    assert_eq!(sub.era(), Era::Dijkstra);
    assert_eq!(sub.hash().to_string(), SUBTX_HASH);

    let sub_inputs = sub.inputs();
    assert_eq!(sub_inputs.len(), 1);
    assert_eq!(sub_inputs[0].hash().to_string(), PAYMENT_TX_HASH);
    assert_eq!(sub_inputs[0].index(), 0);

    let sub_outputs = sub.outputs();
    assert_eq!(sub_outputs.len(), 2);
    assert_eq!(
        sub_outputs[0].address().unwrap().to_bech32().unwrap(),
        ADDR_UTXO2
    );
    assert_eq!(sub_outputs[0].value().coin(), 4_000_000);
    assert_eq!(
        sub_outputs[1].address().unwrap().to_bech32().unwrap(),
        ADDR_UTXO1
    );
    assert_eq!(sub_outputs[1].value().coin(), 6_000_000);

    let sub_encoded = sub.encode();
    assert_eq!(
        sub_encoded.as_slice(),
        slice_single_sub_transaction(subtx_raw_txs[0]),
        "sub-tx re-encoding differs from raw block bytes"
    );
    let sub_redecoded: dijkstra::SubTransaction =
        minicbor::decode(&sub_encoded).expect("decode re-encoded sub-tx");
    assert_eq!(minicbor::to_vec(&sub_redecoded).unwrap(), sub_encoded);

    let inner_tx = top_tx.as_dijkstra().expect("dijkstra tx");
    let guards = inner_tx
        .transaction_body
        .guards
        .as_ref()
        .expect("top-level tx must carry guards");
    match guards {
        dijkstra::Guards::Credentials(creds) => {
            assert_eq!(creds.len(), 1);
            assert!(matches!(creds[0], dijkstra::StakeCredential::ScriptHash(_)));
        }
        other => panic!("expected script-hash credential guard, found {other:?}"),
    }

    let native_scripts = inner_tx
        .transaction_witness_set
        .native_script
        .as_ref()
        .expect("native guard witness script");
    assert_eq!(native_scripts.len(), 1);
    match &*native_scripts[0] {
        dijkstra::NativeScript::ScriptPubkey(key_hash) => {
            assert_eq!(key_hash.to_string(), GUARD_KEY_HASH);
        }
        other => panic!("expected ScriptPubkey native guard script, found {other:?}"),
    }
}
