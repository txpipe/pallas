use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::hint::black_box;
use std::io::Read;
use std::path::Path;

use criterion::{Criterion, criterion_group, criterion_main};
use flate2::read::GzDecoder;
use pallas_codec::minicbor;
use pallas_codec::utils::{Bytes, CborWrap, KeepRaw, KeyValuePairs, MaybeIndefArray};
use pallas_crypto::hash::Hash;
use pallas_plutus::uplc::cost::CostModelVariant;
use pallas_plutus::uplc::flat::{ScopeCheckMode, check_scope, decode_program_unrestricted};
use pallas_plutus::uplc::{
    CostModel, Data, ExBudget, Language, ProtocolVersion, SemanticsVariant, decode_script,
};
use pallas_primitives::conway::{
    Coin, DatumOption, PlutusData, PlutusScript, PostAlonzoTransactionOutput, Redeemer,
    RedeemerTag, ScriptRef, TransactionInput, TransactionOutput, Tx, Value,
};
use pallas_primitives::{BigInt, BoundedBytes, Constr, Int};
use tar::Archive;

const CONFORMANCE_ARCHIVE: &str = "tests/data/conformance-1.73.0.0.tar.gz";
const DEFAULT_COST_MODEL_PARAMS_FILE: &str = "tests/data/default-cost-model-params-1.73.0.0.txt";

const FIXTURE_SCRIPT_HEX: &str = "58a701010032323232323225333002323232323253330073370e900118041baa0011323322533300a3370e900018059baa00513232533300f30110021533300c3370e900018069baa00313371e6eb8c040c038dd50039bae3010300e37546020601c6ea800c5858dd7180780098061baa00516300c001300c300d001300937540022c6014601600660120046010004601000260086ea8004526136565734aae7555cf2ab9f5742ae89";

const CONWAY_V3_COST_MODEL: &[i64] = &[
    100788, 420, 1, 1, 1000, 173, 0, 1, 1000, 59957, 4, 1, 11183, 32, 201305, 8356, 4, 16000, 100,
    16000, 100, 16000, 100, 16000, 100, 16000, 100, 16000, 100, 100, 100, 16000, 100, 94375, 32,
    132994, 32, 61462, 4, 72010, 178, 0, 1, 22151, 32, 91189, 769, 4, 2, 85848, 123203, 7305, -900,
    1716, 549, 57, 85848, 0, 1, 1, 1000, 42921, 4, 2, 24548, 29498, 38, 1, 898148, 27279, 1, 51775,
    558, 1, 39184, 1000, 60594, 1, 141895, 32, 83150, 32, 15299, 32, 76049, 1, 13169, 4, 22100, 10,
    28999, 74, 1, 28999, 74, 1, 43285, 552, 1, 44749, 541, 1, 33852, 32, 68246, 32, 72362, 32,
    7243, 32, 7391, 32, 11546, 32, 85848, 123203, 7305, -900, 1716, 549, 57, 85848, 0, 1, 90434,
    519, 0, 1, 74433, 32, 85848, 123203, 7305, -900, 1716, 549, 57, 85848, 0, 1, 1, 85848, 123203,
    7305, -900, 1716, 549, 57, 85848, 0, 1, 955506, 213312, 0, 2, 270652, 22588, 4, 1457325, 64566,
    4, 20467, 1, 4, 0, 141992, 32, 100788, 420, 1, 1, 81663, 32, 59498, 32, 20142, 32, 24588, 32,
    20744, 32, 25933, 32, 24623, 32, 43053543, 10, 53384111, 14333, 10, 43574283, 26308, 10, 16000,
    100, 16000, 100, 962335, 18, 2780678, 6, 442008, 1, 52538055, 3756, 18, 267929, 18, 76433006,
    8868, 18, 52948122, 18, 1995836, 36, 3227919, 12, 901022, 1, 166917843, 4307, 36, 284546, 36,
    158221314, 26549, 36, 74698472, 36, 333849714, 1, 254006273, 72, 2174038, 72, 2261318, 64571,
    4, 207616, 8310, 4, 1293828, 28716, 63, 0, 1, 1006041, 43623, 251, 0, 1, 100181, 726, 719, 0,
    1, 100181, 726, 719, 0, 1, 100181, 726, 719, 0, 1, 107878, 680, 0, 1, 95336, 1, 281145, 18848,
    0, 1, 180194, 159, 1, 1, 158519, 8942, 0, 1, 159378, 8813, 0, 1, 107490, 3298, 1, 106057, 655,
    1, 1964219, 24520, 3,
];

const EXPECTED_CONWAY4_SCRIPT_CONTEXT_CBOR: &str = "d8799fd8799f82d8799fd8799f5820b0a649f2b1fa7d0553d7eb3815fe1d36e893f7a18322be661991be7777f104ab00ffd8799fd8799fd87a9f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffd87a9fffffa140a1401a05fa020dd87b9fd8799f4568656c6c6fffffd87a9fffffffd8799fd8799f5820b0a649f2b1fa7d0553d7eb3815fe1d36e893f7a18322be661991be7777f104ab01ffd8799fd8799fd8799f581c5c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2ffd8799fd8799fd8799f581ce8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cbaffffffffa140a1401a9841a75ed8799fffd87a9fffffff81d8799fd8799f58205a3b16ae983c3623b6f516a1a1bcafc124ddd7bebf8406f541c27f24a97d8d8c00ffd8799fd8799fd87a9f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffd87a9fffffa140a1401a0018cb26d8799fffd8799f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffffff81d8799fd8799fd8799f581c5c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2ffd8799fd8799fd8799f581ce8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cbaffffffffa140a1401a9e38e8b8d8799fffd87a9fffff1a0002c0b3a080a0d8799fd8799fd8799fffd87a9fffffd8799fd87b9fffd87a9fffffff80a1d87a9fd8799f5820b0a649f2b1fa7d0553d7eb3815fe1d36e893f7a18322be661991be7777f104ab00ffffd8799f4568656c6c6fffa05820b41ebebf5234b645f9b0767ac541e1d9ea680b763d9b105554ef3b41acdbd36fa080d87a9fffd87a9fffffd8799f4568656c6c6fffd87a9fd8799f5820b0a649f2b1fa7d0553d7eb3815fe1d36e893f7a18322be661991be7777f104ab00ffd8799fd8799f4568656c6c6fffffffff";

const EXPECTED_CONWAY5_SCRIPT_CONTEXT_CBOR: &str = "d8799fd8799f81d8799fd8799f5820b499a7ceb73438b43d715c71a4bd619276f2e0b1883b5e870efd730a2fe8627000ffd8799fd8799fd87a9f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffd87a9fffffa140a1401a001e8480d87b9fd8799f4568656c6c6fffffd87a9fffffff81d8799fd8799f5820decc54303906cd11d6edbcaac049baa9959adfee815e1736a4d364094c98e41900ffd8799fd8799fd87a9f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffd87a9fffffa140a1401a0018cb26d8799fffd8799f581cfaae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9fffffff81d8799fd8799fd8799f581c5c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2ffd8799fd8799fd8799f581ce8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cbaffffffffa140a1401a001bc9fdd8799fffd87a9fffff1a0002ba83a080a0d8799fd8799fd8799fffd87a9fffffd8799fd87b9fffd87a9fffffff80a1d87a9fd8799f5820b499a7ceb73438b43d715c71a4bd619276f2e0b1883b5e870efd730a2fe8627000ffffd8799f4568656c6c6fffa058203e1ae85c08b610d5d03e67cf90e78980d1d2f54ffc50c21672e24180b450d354a080d87a9fffd87a9fffffd8799f4568656c6c6fffd87a9fd8799f5820b499a7ceb73438b43d715c71a4bd619276f2e0b1883b5e870efd730a2fe8627000ffd8799fd8799f4568656c6c6fffffffff";

const EXPECTED_UNITS: ExBudget = ExBudget::new(6_218_182, 19_728);

fn load_conformance_inputs() -> (CostModel, Vec<Vec<u8>>) {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let params_path = manifest_dir.join(DEFAULT_COST_MODEL_PARAMS_FILE);
    let text = fs::read_to_string(&params_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", params_path.display()));
    let mut seen = BTreeSet::new();
    let mut params = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, raw_value) = line.split_once(' ').expect("expected `<name> <value>`");
        assert!(seen.insert(name.to_owned()), "duplicate param `{name}`");
        let value: i64 = raw_value.parse().expect("valid i64 param");
        params.push((name.to_owned(), value));
    }
    let costs = CostModel::from_named_params(
        CostModelVariant::E,
        params.iter().map(|(k, v)| (k.as_str(), *v)),
    )
    .expect("valid testing cost model")
    .with_semantics(SemanticsVariant::G);

    let archive_path = manifest_dir.join(CONFORMANCE_ARCHIVE);
    let file = File::open(&archive_path)
        .unwrap_or_else(|err| panic!("failed to open {}: {err}", archive_path.display()));
    let mut archive = Archive::new(GzDecoder::new(file));
    let mut inputs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for entry in archive.entries().expect("read tar entries") {
        let mut entry = entry.expect("read tar entry");
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().expect("entry path").into_owned();
        let Some(parent) = path.parent() else {
            continue;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.ends_with(".flat") && !file_name.ends_with(".flat.expected") {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).expect("read .flat entry");
            inputs.insert(parent.to_string_lossy().replace('\\', "/"), buf);
        }
    }
    (costs, inputs.into_values().collect())
}

fn pd_constr(tag: u64, fields: Vec<PlutusData>) -> PlutusData {
    PlutusData::Constr(Constr {
        tag: 121 + tag,
        any_constructor: None,
        fields: MaybeIndefArray::Indef(fields),
    })
}

fn pd_empty_constr(tag: u64) -> PlutusData {
    PlutusData::Constr(Constr {
        tag: 121 + tag,
        any_constructor: None,
        fields: MaybeIndefArray::Def(Vec::new()),
    })
}

fn pd_int(n: i64) -> PlutusData {
    PlutusData::BigInt(BigInt::Int(Int::from(n)))
}

fn pd_bytes(b: &[u8]) -> PlutusData {
    PlutusData::BoundedBytes(BoundedBytes::from(b.to_vec()))
}

fn pd_out_ref(input: &TransactionInput) -> PlutusData {
    pd_constr(
        0,
        vec![
            pd_bytes(input.transaction_id.as_ref()),
            pd_int(input.index as i64),
        ],
    )
}

fn pd_address(raw: &[u8]) -> PlutusData {
    let header = raw[0];
    let payment_hash = &raw[1..29];
    let payment = if header & 0x10 != 0 {
        pd_constr(1, vec![pd_bytes(payment_hash)])
    } else {
        pd_constr(0, vec![pd_bytes(payment_hash)])
    };
    let staking = if raw.len() == 57 {
        let cred = if header & 0x20 != 0 {
            pd_constr(1, vec![pd_bytes(&raw[29..57])])
        } else {
            pd_constr(0, vec![pd_bytes(&raw[29..57])])
        };
        pd_constr(0, vec![pd_constr(0, vec![cred])])
    } else {
        pd_empty_constr(1)
    };
    pd_constr(0, vec![payment, staking])
}

fn pd_coin_value(coin: Coin) -> PlutusData {
    PlutusData::Map(KeyValuePairs::Def(vec![(
        pd_bytes(&[]),
        PlutusData::Map(KeyValuePairs::Def(vec![(
            pd_bytes(&[]),
            pd_int(coin as i64),
        )])),
    )]))
}

fn pd_datum(opt: Option<&KeepRaw<'_, DatumOption<'_>>>) -> PlutusData {
    match opt {
        None => pd_empty_constr(0),
        Some(d) => match &**d {
            DatumOption::Hash(h) => pd_constr(1, vec![pd_bytes(h.as_ref())]),
            DatumOption::Data(c) => pd_constr(2, vec![(*c.0).clone()]),
        },
    }
}

fn pd_tx_out(out: &TransactionOutput<'_>) -> PlutusData {
    match out {
        TransactionOutput::Legacy(lo) => {
            let pallas_primitives::alonzo::Value::Coin(coin) = lo.amount else {
                panic!("expected coin-only value");
            };
            let datum = match lo.datum_hash {
                None => pd_empty_constr(0),
                Some(h) => pd_constr(1, vec![pd_bytes(h.as_ref())]),
            };
            pd_constr(
                0,
                vec![
                    pd_address(&lo.address),
                    pd_coin_value(coin),
                    datum,
                    pd_empty_constr(1),
                ],
            )
        }
        TransactionOutput::PostAlonzo(po) => {
            let Value::Coin(coin) = po.value else {
                panic!("expected coin-only value");
            };
            let script_ref = match &po.script_ref {
                None => pd_empty_constr(1),
                Some(sr) => match &sr.0 {
                    ScriptRef::PlutusV3Script(s) => {
                        let mut pre = Vec::with_capacity(1 + s.0.len());
                        pre.push(3);
                        pre.extend_from_slice(&s.0);
                        pd_constr(
                            0,
                            vec![pd_bytes(
                                &pallas_crypto::hash::Hasher::<224>::hash(&pre)[..],
                            )],
                        )
                    }
                    _ => panic!("expected V3 script ref"),
                },
            };
            pd_constr(
                0,
                vec![
                    pd_address(&po.address),
                    pd_coin_value(coin),
                    pd_datum(po.datum_option.as_ref()),
                    script_ref,
                ],
            )
        }
    }
}

fn build_v3_script_context(
    tx: &Tx<'_>,
    tx_hash: Hash<32>,
    utxos: &BTreeMap<(Hash<32>, u64), PostAlonzoTransactionOutput<'_>>,
    redeemer: &Redeemer,
    datum: &PlutusData,
) -> PlutusData {
    let mut inputs: Vec<TransactionInput> = tx.transaction_body.inputs.clone().to_vec();
    inputs.sort_by(|a, b| {
        (a.transaction_id.as_ref(), a.index).cmp(&(b.transaction_id.as_ref(), b.index))
    });
    let pd_inputs = inputs
        .iter()
        .map(|inp| {
            let out = utxos
                .get(&(inp.transaction_id, inp.index))
                .expect("input utxo present");
            pd_constr(
                0,
                vec![
                    pd_out_ref(inp),
                    pd_tx_out(&TransactionOutput::PostAlonzo(KeepRaw::from(out.clone()))),
                ],
            )
        })
        .collect();

    let mut refs: Vec<TransactionInput> = tx
        .transaction_body
        .reference_inputs
        .as_ref()
        .unwrap()
        .clone()
        .to_vec();
    refs.sort_by(|a, b| {
        (a.transaction_id.as_ref(), a.index).cmp(&(b.transaction_id.as_ref(), b.index))
    });
    let pd_refs = refs
        .iter()
        .map(|inp| {
            let out = utxos
                .get(&(inp.transaction_id, inp.index))
                .expect("ref utxo present");
            pd_constr(
                0,
                vec![
                    pd_out_ref(inp),
                    pd_tx_out(&TransactionOutput::PostAlonzo(KeepRaw::from(out.clone()))),
                ],
            )
        })
        .collect();

    let pd_outputs = tx.transaction_body.outputs.iter().map(pd_tx_out).collect();

    let pd_valid_range = pd_constr(
        0,
        vec![
            pd_constr(0, vec![pd_empty_constr(0), pd_empty_constr(1)]),
            pd_constr(0, vec![pd_empty_constr(2), pd_empty_constr(1)]),
        ],
    );

    let spent_input = &inputs[redeemer.index as usize];
    let pd_redeemers = PlutusData::Map(KeyValuePairs::Def(vec![(
        pd_constr(1, vec![pd_out_ref(spent_input)]),
        redeemer.data.clone(),
    )]));

    let tx_info = pd_constr(
        0,
        vec![
            PlutusData::Array(MaybeIndefArray::Indef(pd_inputs)),
            PlutusData::Array(MaybeIndefArray::Indef(pd_refs)),
            PlutusData::Array(MaybeIndefArray::Indef(pd_outputs)),
            pd_int(tx.transaction_body.fee as i64),
            PlutusData::Map(KeyValuePairs::Def(Vec::new())),
            PlutusData::Array(MaybeIndefArray::Def(Vec::new())),
            PlutusData::Map(KeyValuePairs::Def(Vec::new())),
            pd_valid_range,
            PlutusData::Array(MaybeIndefArray::Def(Vec::new())),
            pd_redeemers,
            PlutusData::Map(KeyValuePairs::Def(Vec::new())),
            pd_bytes(tx_hash.as_ref()),
            PlutusData::Map(KeyValuePairs::Def(Vec::new())),
            PlutusData::Array(MaybeIndefArray::Def(Vec::new())),
            pd_empty_constr(1),
            pd_empty_constr(1),
        ],
    );

    let script_info = pd_constr(
        1,
        vec![pd_out_ref(spent_input), pd_constr(0, vec![datum.clone()])],
    );

    pd_constr(0, vec![tx_info, redeemer.data.clone(), script_info])
}

struct ScriptExecFixture {
    name: &'static str,
    script_cbor: Vec<u8>,
    script_context: Data,
    cost_model: CostModel,
    protocol: ProtocolVersion,
}

struct UtxoSpec<'a> {
    idx: usize,
    is_ref: bool,
    addr_hex: &'a str,
    coin: u64,
    datum: Option<&'a [u8]>,
    script_hex: Option<&'a str>,
}

fn build_tx_fixture(
    name: &'static str,
    tx_hex: &str,
    expected_tx_hash_hex: &str,
    utxo_specs: &[UtxoSpec<'_>],
    expected_sc_cbor_hex: &str,
) -> ScriptExecFixture {
    let tx_cbor = hex::decode(tx_hex.trim()).expect("valid tx hex");
    let tx: Tx = minicbor::decode(&tx_cbor).expect("decode conway tx");
    let tx_hash: Hash<32> = expected_tx_hash_hex.parse().expect("valid tx hash");
    let inputs = tx.transaction_body.inputs.clone().to_vec();
    let refs = tx
        .transaction_body
        .reference_inputs
        .as_ref()
        .unwrap()
        .clone()
        .to_vec();

    let mut datum_bufs: Vec<Vec<u8>> = Vec::new();
    for spec in utxo_specs {
        if let Some(bytes) = spec.datum {
            let opt = DatumOption::Data(CborWrap(minicbor::decode(bytes).unwrap()));
            datum_bufs.push(minicbor::to_vec(opt).unwrap());
        } else {
            datum_bufs.push(Vec::new());
        }
    }

    let mut script_cbor = Vec::new();
    let mut utxos = BTreeMap::new();
    let mut datum_plutus: Option<PlutusData> = None;

    for (i, spec) in utxo_specs.iter().enumerate() {
        let inp = if spec.is_ref {
            &refs[spec.idx]
        } else {
            &inputs[spec.idx]
        };
        let datum_option = if let Some(datum_bytes) = spec.datum {
            datum_plutus = Some(minicbor::decode(datum_bytes).unwrap());
            Some(minicbor::decode::<KeepRaw<'_, DatumOption>>(&datum_bufs[i]).unwrap())
        } else {
            None
        };
        let script_ref = spec.script_hex.map(|sh| {
            let raw = hex::decode(sh).unwrap();
            script_cbor = raw.clone();
            CborWrap(ScriptRef::PlutusV3Script(PlutusScript::<3>(Bytes::from(
                raw,
            ))))
        });
        utxos.insert(
            (inp.transaction_id, inp.index),
            PostAlonzoTransactionOutput {
                address: Bytes::from(hex::decode(spec.addr_hex).unwrap()),
                value: Value::Coin(spec.coin),
                datum_option,
                script_ref,
            },
        );
    }

    let redeemer = match &**tx.transaction_witness_set.redeemer.as_ref().unwrap() {
        pallas_primitives::conway::Redeemers::List(rs) => {
            assert_eq!(rs.len(), 1);
            assert_eq!(rs[0].tag, RedeemerTag::Spend);
            rs[0].clone()
        }
        pallas_primitives::conway::Redeemers::Map(kvs) => {
            assert_eq!(kvs.len(), 1);
            let (k, v) = kvs.iter().next().unwrap();
            assert_eq!(k.tag, RedeemerTag::Spend);
            Redeemer {
                tag: k.tag,
                index: k.index,
                data: v.data.clone(),
                ex_units: v.ex_units,
            }
        }
    };

    let sc_plutus = build_v3_script_context(
        &tx,
        tx_hash,
        &utxos,
        &redeemer,
        datum_plutus.as_ref().expect("spend datum present"),
    );
    let expected_plutus: PlutusData =
        minicbor::decode(&hex::decode(expected_sc_cbor_hex).expect("valid expected sc cbor hex"))
            .expect("decode expected script context");
    let script_context = Data::try_from(sc_plutus).expect("convert script context to Data");
    let expected_data =
        Data::try_from(expected_plutus).expect("convert expected script context to Data");
    assert_eq!(
        script_context, expected_data,
        "{name} script context must match pallas-validate"
    );
    let protocol = ProtocolVersion::new(9, 0);
    let cost_model = CostModel::from_ledger(Language::V3, protocol, CONWAY_V3_COST_MODEL)
        .expect("valid Conway V3 cost model");

    // Verify decode + eval outcome and exact ExBudget once in setup.
    let program = decode_script(&script_cbor, Language::V3, protocol)
        .expect("decode fixture script")
        .apply_data(script_context.clone());
    let outcome = program.eval(&cost_model, ExBudget::new(10_000_000_000, 14_000_000));
    assert!(
        outcome.result.is_ok(),
        "{name} evaluation failed: {:?}",
        outcome.result
    );
    assert_eq!(
        outcome.spent, EXPECTED_UNITS,
        "{name} ExBudget mismatch against baseline"
    );

    ScriptExecFixture {
        name,
        script_cbor,
        script_context,
        cost_model,
        protocol,
    }
}

fn load_fixture_executions() -> Vec<ScriptExecFixture> {
    let datum = hex::decode("d8799f4568656c6c6fff").unwrap();
    let c4 = build_tx_fixture(
        "conway4_spend_0",
        include_str!("../../test_data/conway4.tx"),
        "b41ebebf5234b645f9b0767ac541e1d9ea680b763d9b105554ef3b41acdbd36f",
        &[
            UtxoSpec {
                idx: 1,
                is_ref: false,
                addr_hex: "70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
                coin: 100270605,
                datum: Some(&datum),
                script_hex: None,
            },
            UtxoSpec {
                idx: 0,
                is_ref: false,
                addr_hex: "005c5c318d01f729e205c95eb1b02d623dd10e78ea58f72d0c13f892b2e8904edc699e2f0ce7b72be7cec991df651a222e2ae9244eb5975cba",
                coin: 2554439518,
                datum: None,
                script_hex: None,
            },
            UtxoSpec {
                idx: 0,
                is_ref: true,
                addr_hex: "70faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
                coin: 1624870,
                datum: None,
                script_hex: Some(FIXTURE_SCRIPT_HEX),
            },
        ],
        EXPECTED_CONWAY4_SCRIPT_CONTEXT_CBOR,
    );
    let c5 = build_tx_fixture(
        "conway5_spend_0",
        include_str!("../../test_data/conway5.tx"),
        "3e1ae85c08b610d5d03e67cf90e78980d1d2f54ffc50c21672e24180b450d354",
        &[
            UtxoSpec {
                idx: 0,
                is_ref: false,
                addr_hex: "71faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
                coin: 2000000,
                datum: Some(&datum),
                script_hex: None,
            },
            UtxoSpec {
                idx: 0,
                is_ref: true,
                addr_hex: "71faae60072c45d121b6e58ae35c624693ee3dad9ea8ed765eb6f76f9f",
                coin: 1624870,
                datum: None,
                script_hex: Some(FIXTURE_SCRIPT_HEX),
            },
        ],
        EXPECTED_CONWAY5_SCRIPT_CONTEXT_CBOR,
    );
    vec![c4, c5]
}

fn bench_conformance(c: &mut Criterion) {
    let (costs, inputs) = load_conformance_inputs();
    let mut group = c.benchmark_group("conformance");
    group.sample_size(20);
    group.bench_function("decode_and_eval", |b| {
        b.iter(|| {
            for input in &inputs {
                if let Ok(program) = decode_program_unrestricted(black_box(input))
                    && check_scope(&program.term, ScopeCheckMode::Full).is_ok()
                {
                    let outcome = program.eval_counting(black_box(&costs));
                    let _ = black_box(outcome.spent);
                }
            }
        })
    });
    group.finish();
}

fn bench_fixtures(c: &mut Criterion) {
    let fixtures = load_fixture_executions();
    let budget = ExBudget::new(10_000_000_000, 14_000_000);
    let mut group = c.benchmark_group("fixtures");
    for f in &fixtures {
        group.bench_function(f.name, |b| {
            b.iter(|| {
                let program = decode_script(black_box(&f.script_cbor), Language::V3, f.protocol)
                    .unwrap()
                    .apply_data(black_box(f.script_context.clone()));
                black_box(program.eval(black_box(&f.cost_model), budget).spent)
            })
        });
    }
    group.bench_function("all", |b| {
        b.iter(|| {
            let mut total = ExBudget::ZERO;
            for f in &fixtures {
                let program = decode_script(black_box(&f.script_cbor), Language::V3, f.protocol)
                    .unwrap()
                    .apply_data(black_box(f.script_context.clone()));
                total = total.saturating_add(program.eval(black_box(&f.cost_model), budget).spent);
            }
            black_box(total)
        })
    });
    group.finish();
}

criterion_group!(benches, bench_conformance, bench_fixtures);
criterion_main!(benches);
