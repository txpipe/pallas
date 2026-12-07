//! Decoding and encoding results of inputs written in unusual but accepted forms.

use pallas_codec::minicbor::{self, Encode};
use pallas_primitives::{
    RationalNumber, Relay, StakeCredential, alonzo, babbage,
    conway::{self, Anchor, Constitution, DRep, Vote, Voter, VotingProcedure},
};

const HASH: &str = "581c11111111111111111111111111111111111111111111111111111111";
const HASH32: &str = "58201111111111111111111111111111111111111111111111111111111111111111";

/// The value of type `$t` decoded from `$hex` and the position it ended at, or the error.
macro_rules! decoded {
    ($t:ty, $hex:expr) => {{
        let bytes = hex::decode($hex).unwrap();
        let mut d = minicbor::Decoder::new(&bytes);
        match d.decode::<$t>() {
            Ok(value) => format!("Ok({value:?}) at {}", d.position()),
            Err(error) => format!("Err({error})"),
        }
    }};
}

fn encoded<T: Encode<()>>(value: &T) -> String {
    hex::encode(minicbor::to_vec(value).unwrap())
}

/// A Babbage header body ending in the protocol version `version`.
fn header_body(version: &str) -> String {
    format!("8a0000f6404082404000{HASH32}8440000040{version}")
}

fn anchor() -> Anchor {
    Anchor {
        url: "a".to_string(),
        content_hash: [0x11; 32].into(),
    }
}

fn cases() -> Vec<(&'static str, String)> {
    let credential = format!("8200{HASH}");
    vec![
        (
            "credential definite",
            decoded!(StakeCredential, &credential),
        ),
        (
            "credential indefinite",
            decoded!(StakeCredential, format!("9f00{HASH}ff")),
        ),
        (
            "credential with an extra element",
            decoded!(StakeCredential, format!("8300{HASH}00")),
        ),
        ("relay definite", decoded!(Relay, "820263616263")),
        ("relay indefinite", decoded!(Relay, "9f0263616263ff")),
        (
            "relay with an extra element",
            decoded!(Relay, "83026361626300"),
        ),
        ("rational definite", decoded!(RationalNumber, "d81e820102")),
        (
            "rational indefinite",
            decoded!(RationalNumber, "d81e9f0102ff"),
        ),
        (
            "rational of three numbers",
            decoded!(RationalNumber, "d81e83010203"),
        ),
        (
            "native script definite",
            decoded!(alonzo::NativeScript, "820501"),
        ),
        (
            "native script indefinite",
            decoded!(alonzo::NativeScript, "9f0501ff"),
        ),
        (
            "native script list indefinite",
            decoded!(alonzo::NativeScript, "9f0180ff"),
        ),
        ("drep definite", decoded!(DRep, format!("8201{HASH}"))),
        ("drep abstain definite", decoded!(DRep, "8102")),
        ("drep indefinite", decoded!(DRep, format!("9f01{HASH}ff"))),
        ("drep abstain indefinite", decoded!(DRep, "9f02ff")),
        ("drep with an extra element", decoded!(DRep, "820300")),
        ("voter definite", decoded!(Voter, format!("8204{HASH}"))),
        ("voter indefinite", decoded!(Voter, format!("9f04{HASH}ff"))),
        (
            "voter with an extra element",
            decoded!(Voter, format!("8304{HASH}00")),
        ),
        (
            "alonzo value definite",
            decoded!(alonzo::Value, format!("8201a1{HASH}a14001")),
        ),
        ("alonzo coin", decoded!(alonzo::Value, "01")),
        (
            "alonzo value indefinite",
            decoded!(alonzo::Value, format!("9f01a1{HASH}a14001ff")),
        ),
        (
            "alonzo value with an extra element",
            decoded!(alonzo::Value, format!("8301a1{HASH}a1400100")),
        ),
        (
            "conway value definite",
            decoded!(conway::Value, format!("8201a1{HASH}a14001")),
        ),
        ("conway coin", decoded!(conway::Value, "01")),
        (
            "conway value indefinite",
            decoded!(conway::Value, format!("9f01a1{HASH}a14001ff")),
        ),
        (
            "conway value with an extra element",
            decoded!(conway::Value, format!("8301a1{HASH}a1400100")),
        ),
        (
            "datum option definite",
            decoded!(babbage::DatumOption, format!("8200{HASH32}")),
        ),
        (
            "datum option indefinite",
            decoded!(babbage::DatumOption, format!("9f00{HASH32}ff")),
        ),
        (
            "datum option with an extra element",
            decoded!(babbage::DatumOption, format!("8300{HASH32}00")),
        ),
        (
            "header version definite",
            decoded!(babbage::HeaderBody, header_body("820900")),
        ),
        (
            "header version indefinite",
            decoded!(babbage::HeaderBody, header_body("9f0900ff")),
        ),
        (
            "header version of three numbers",
            decoded!(babbage::HeaderBody, header_body("83090000")),
        ),
        (
            "alonzo update version definite",
            decoded!(alonzo::ProtocolParamUpdate, "a10e820600"),
        ),
        (
            "alonzo update version null",
            decoded!(alonzo::ProtocolParamUpdate, "a10ef6"),
        ),
        (
            "alonzo update version indefinite",
            decoded!(alonzo::ProtocolParamUpdate, "a10e9f0600ff"),
        ),
        (
            "alonzo update version of three numbers",
            decoded!(alonzo::ProtocolParamUpdate, "a10e83060000"),
        ),
        (
            "babbage update version definite",
            decoded!(babbage::ProtocolParamUpdate, "a10e820700"),
        ),
        (
            "babbage update version indefinite",
            decoded!(babbage::ProtocolParamUpdate, "a10e9f0700ff"),
        ),
        (
            "babbage update version of three numbers",
            decoded!(babbage::ProtocolParamUpdate, "a10e83070000"),
        ),
        (
            "voting procedure with an anchor",
            encoded(&VotingProcedure {
                vote: Vote::Yes,
                anchor: Some(anchor()),
            }),
        ),
        (
            "voting procedure without an anchor",
            encoded(&VotingProcedure {
                vote: Vote::Yes,
                anchor: None,
            }),
        ),
        (
            "constitution with a guardrail script",
            encoded(&Constitution {
                anchor: anchor(),
                guardrail_script: Some([0x11; 28].into()),
            }),
        ),
        (
            "constitution without a guardrail script",
            encoded(&Constitution {
                anchor: anchor(),
                guardrail_script: None,
            }),
        ),
        (
            "alonzo certificate indefinite",
            decoded!(alonzo::Certificate, format!("9f00{credential}ff")),
        ),
        (
            "conway certificate indefinite",
            decoded!(conway::Certificate, format!("9f00{credential}ff")),
        ),
        (
            "babbage script reference indefinite",
            decoded!(babbage::ScriptRef, "9f014100ff"),
        ),
        (
            "conway script reference indefinite",
            decoded!(conway::ScriptRef, "9f034100ff"),
        ),
        (
            "conway gov action indefinite",
            decoded!(conway::GovAction, "9f06ff"),
        ),
        (
            "conway hard fork version indefinite",
            decoded!(conway::GovAction, "8301f69f0900ff"),
        ),
        (
            "conway hard fork version of three numbers",
            decoded!(conway::GovAction, "8301f683090000"),
        ),
    ]
}

/// Each case's result.
const EXPECTED: &[(&str, &str)] = &[
    (
        "credential definite",
        "Ok(AddrKeyhash(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 32",
    ),
    (
        "credential indefinite",
        "Ok(AddrKeyhash(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 33",
    ),
    (
        "credential with an extra element",
        "Ok(AddrKeyhash(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 33",
    ),
    ("relay definite", "Ok(MultiHostName(\"abc\")) at 6"),
    ("relay indefinite", "Ok(MultiHostName(\"abc\")) at 7"),
    (
        "relay with an extra element",
        "Ok(MultiHostName(\"abc\")) at 7",
    ),
    (
        "rational definite",
        "Ok(RationalNumber { numerator: 1, denominator: 2 }) at 5",
    ),
    (
        "rational indefinite",
        "Ok(RationalNumber { numerator: 1, denominator: 2 }) at 6",
    ),
    (
        "rational of three numbers",
        "Ok(RationalNumber { numerator: 1, denominator: 2 }) at 6",
    ),
    ("native script definite", "Ok(InvalidHereafter(1)) at 3"),
    ("native script indefinite", "Ok(InvalidHereafter(1)) at 4"),
    ("native script list indefinite", "Ok(ScriptAll([])) at 4"),
    (
        "drep definite",
        "Ok(Script(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 32",
    ),
    ("drep abstain definite", "Ok(Abstain) at 2"),
    (
        "drep indefinite",
        "Ok(Script(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 33",
    ),
    ("drep abstain indefinite", "Ok(Abstain) at 3"),
    ("drep with an extra element", "Ok(NoConfidence) at 3"),
    (
        "voter definite",
        "Ok(StakePoolKey(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 32",
    ),
    (
        "voter indefinite",
        "Ok(StakePoolKey(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 33",
    ),
    (
        "voter with an extra element",
        "Ok(StakePoolKey(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"))) at 33",
    ),
    (
        "alonzo value definite",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): 1}})) at 36",
    ),
    ("alonzo coin", "Ok(Coin(1)) at 1"),
    (
        "alonzo value indefinite",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): 1}})) at 37",
    ),
    (
        "alonzo value with an extra element",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): 1}})) at 37",
    ),
    (
        "conway value definite",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): PositiveCoin(1)}})) at 36",
    ),
    ("conway coin", "Ok(Coin(1)) at 1"),
    (
        "conway value indefinite",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): PositiveCoin(1)}})) at 37",
    ),
    (
        "conway value with an extra element",
        "Ok(Multiasset(1, {Hash<28>(\"11111111111111111111111111111111111111111111111111111111\"): {Bytes(ByteVec([])): PositiveCoin(1)}})) at 37",
    ),
    (
        "datum option definite",
        "Ok(Hash(Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"))) at 36",
    ),
    (
        "datum option indefinite",
        "Ok(Hash(Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"))) at 37",
    ),
    (
        "datum option with an extra element",
        "Ok(Hash(Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"))) at 37",
    ),
    (
        "header version definite",
        "Ok(HeaderBody { block_number: 0, slot: 0, prev_hash: None, issuer_vkey: Bytes(ByteVec([])), vrf_vkey: Bytes(ByteVec([])), vrf_result: VrfCert(Bytes(ByteVec([])), Bytes(ByteVec([]))), block_body_size: 0, block_body_hash: Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"), operational_cert: OperationalCert { operational_cert_hot_vkey: Bytes(ByteVec([])), operational_cert_sequence_number: 0, operational_cert_kes_period: 0, operational_cert_sigma: Bytes(ByteVec([])) }, protocol_version: (9, 0) }) at 52",
    ),
    (
        "header version indefinite",
        "Ok(HeaderBody { block_number: 0, slot: 0, prev_hash: None, issuer_vkey: Bytes(ByteVec([])), vrf_vkey: Bytes(ByteVec([])), vrf_result: VrfCert(Bytes(ByteVec([])), Bytes(ByteVec([]))), block_body_size: 0, block_body_hash: Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"), operational_cert: OperationalCert { operational_cert_hot_vkey: Bytes(ByteVec([])), operational_cert_sequence_number: 0, operational_cert_kes_period: 0, operational_cert_sigma: Bytes(ByteVec([])) }, protocol_version: (9, 0) }) at 53",
    ),
    (
        "header version of three numbers",
        "Ok(HeaderBody { block_number: 0, slot: 0, prev_hash: None, issuer_vkey: Bytes(ByteVec([])), vrf_vkey: Bytes(ByteVec([])), vrf_result: VrfCert(Bytes(ByteVec([])), Bytes(ByteVec([]))), block_body_size: 0, block_body_hash: Hash<32>(\"1111111111111111111111111111111111111111111111111111111111111111\"), operational_cert: OperationalCert { operational_cert_hot_vkey: Bytes(ByteVec([])), operational_cert_sequence_number: 0, operational_cert_kes_period: 0, operational_cert_sigma: Bytes(ByteVec([])) }, protocol_version: (9, 0) }) at 53",
    ),
    (
        "alonzo update version definite",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, decentralization_constant: None, extra_entropy: None, protocol_version: Some((6, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 5",
    ),
    (
        "alonzo update version null",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, decentralization_constant: None, extra_entropy: None, protocol_version: None, min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 3",
    ),
    (
        "alonzo update version indefinite",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, decentralization_constant: None, extra_entropy: None, protocol_version: Some((6, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 6",
    ),
    (
        "alonzo update version of three numbers",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, decentralization_constant: None, extra_entropy: None, protocol_version: Some((6, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 6",
    ),
    (
        "babbage update version definite",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, protocol_version: Some((7, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 5",
    ),
    (
        "babbage update version indefinite",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, protocol_version: Some((7, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 6",
    ),
    (
        "babbage update version of three numbers",
        "Ok(ProtocolParamUpdate { minfee_a: None, minfee_b: None, max_block_body_size: None, max_transaction_size: None, max_block_header_size: None, key_deposit: None, pool_deposit: None, maximum_epoch: None, desired_number_of_stake_pools: None, pool_pledge_influence: None, expansion_rate: None, treasury_growth_rate: None, protocol_version: Some((7, 0)), min_pool_cost: None, ada_per_utxo_byte: None, cost_models_for_script_languages: None, execution_costs: None, max_tx_ex_units: None, max_block_ex_units: None, max_value_size: None, collateral_percentage: None, max_collateral_inputs: None }) at 6",
    ),
    (
        "voting procedure with an anchor",
        "820182616158201111111111111111111111111111111111111111111111111111111111111111",
    ),
    ("voting procedure without an anchor", "8201f6"),
    (
        "constitution with a guardrail script",
        "8282616158201111111111111111111111111111111111111111111111111111111111111111581c11111111111111111111111111111111111111111111111111111111",
    ),
    (
        "constitution without a guardrail script",
        "8282616158201111111111111111111111111111111111111111111111111111111111111111f6",
    ),
    (
        "alonzo certificate indefinite",
        "Ok(StakeRegistration(AddrKeyhash(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\")))) at 35",
    ),
    (
        "conway certificate indefinite",
        "Ok(StakeRegistration(AddrKeyhash(Hash<28>(\"11111111111111111111111111111111111111111111111111111111\")))) at 35",
    ),
    (
        "babbage script reference indefinite",
        "Ok(PlutusV1Script(PlutusScript(Bytes(ByteVec([0]))))) at 5",
    ),
    (
        "conway script reference indefinite",
        "Ok(PlutusV3Script(PlutusScript(Bytes(ByteVec([0]))))) at 5",
    ),
    ("conway gov action indefinite", "Ok(Information) at 3"),
    (
        "conway hard fork version indefinite",
        "Ok(HardForkInitiation(None, (9, 0))) at 7",
    ),
    (
        "conway hard fork version of three numbers",
        "Ok(HardForkInitiation(None, (9, 0))) at 7",
    ),
];

#[test]
fn each_case_has_its_expected_result() {
    let cases = cases();
    let names: Vec<_> = cases.iter().map(|(name, _)| *name).collect();
    let expected_names: Vec<_> = EXPECTED.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        expected_names,
        "every case needs one expected result, in order:\n{}",
        cases
            .iter()
            .map(|(name, result)| format!("    ({name:?}, {result:?}),"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let held: Vec<_> = cases.iter().zip(EXPECTED).collect();
    assert!(!held.is_empty());
    let wrong: Vec<_> = held
        .iter()
        .filter(|((_, result), (_, expected))| result != expected)
        .map(|((name, result), (_, expected))| {
            format!("{name}:\n  expected {expected}\n  got      {result}")
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        held.len(),
        wrong.join("\n")
    );
}
