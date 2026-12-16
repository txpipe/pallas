//! Native scripts with nodes in either array length form, alone and inside a
//! UTxO query reply.
use pallas_codec::minicbor::{self, Decoder};
use pallas_network::miniprotocols::{
    localstate::queries_v16::{TransactionOutput, UTxOByAddress},
    localtxsubmission::primitives::{NativeScript, ScriptRef},
};

use NativeScript::{
    InvalidBefore, InvalidHereafter, ScriptAll, ScriptAny, ScriptNOfK, ScriptPubkey,
};

/// Decodes a whole script, checking that the decoder stops at its last byte.
fn decode_all(wire: &str) -> NativeScript {
    let bytes = hex::decode(wire).unwrap();
    let mut d = Decoder::new(&bytes);
    let script = d.decode().unwrap();
    assert_eq!(d.position(), bytes.len(), "{wire}");
    script
}

/// A reply with two outputs, the first of which holds `script` as its
/// reference script.
fn reply(script: &str) -> Vec<u8> {
    let mut script_ref = vec![0x82, 0x00];
    script_ref.extend(hex::decode(script).unwrap());

    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(1).unwrap().map(2).unwrap();
    for index in 0..2u8 {
        e.array(2).unwrap().bytes(&[7; 32]).unwrap();
        e.u8(index).unwrap();
        e.map(if index == 0 { 3 } else { 2 }).unwrap();
        e.u8(0).unwrap().bytes(&[0x61; 29]).unwrap();
        e.u8(1).unwrap().u32(1_000_000).unwrap();
        if index == 0 {
            e.u8(3).unwrap().tag(minicbor::data::IanaTag::Cbor).unwrap();
            e.bytes(&script_ref).unwrap();
        }
    }
    e.into_writer()
}

/// Decodes `script` through a reply, as the UTxO queries do.
fn decode_in_reply(script: &str) -> NativeScript {
    let (utxos,): (UTxOByAddress,) = minicbor::decode(&reply(script)).unwrap();
    assert_eq!(utxos.len(), 2);
    let TransactionOutput::Current(output) = &utxos[0].1 else {
        panic!("expected a map output");
    };
    match output.script_ref.clone().unwrap().unwrap() {
        ScriptRef::NativeScript(script) => script,
        other => panic!("expected a native script, got {other:?}"),
    }
}

fn conditions() -> Vec<NativeScript> {
    vec![InvalidBefore(0), InvalidHereafter(0)]
}

#[test]
fn nodes_of_either_length_form_decode_to_the_same_script() {
    let cases = [
        (
            "definite all",
            "820182820400820500",
            ScriptAll(conditions()),
        ),
        (
            "definite any",
            "820282820400820500",
            ScriptAny(conditions()),
        ),
        (
            "definite n of k",
            "83030182820400820500",
            ScriptNOfK(1, conditions()),
        ),
        (
            "indefinite child and child list",
            "82019f9f0400ff820500ff",
            ScriptAll(conditions()),
        ),
        (
            "indefinite child in a definite list",
            "8201829f0400ff820500",
            ScriptAll(conditions()),
        ),
        (
            "indefinite child of any",
            "8202829f0400ff820500",
            ScriptAny(conditions()),
        ),
        (
            "indefinite child of n of k",
            "830301829f0400ff820500",
            ScriptNOfK(1, conditions()),
        ),
        (
            "indefinite all",
            "9f01829f0400ff9f0500ffff",
            ScriptAll(conditions()),
        ),
        (
            "indefinite any",
            "9f029f9f0400ff9f0500ffffff",
            ScriptAny(conditions()),
        ),
        (
            "indefinite n of k",
            "9f03019f9f0400ff9f0500ffffff",
            ScriptNOfK(1, conditions()),
        ),
        (
            "indefinite containers before a sibling",
            "8201839f0180ff9f0280ff9f030080ff",
            ScriptAll(vec![
                ScriptAll(vec![]),
                ScriptAny(vec![]),
                ScriptNOfK(0, vec![]),
            ]),
        ),
        (
            "indefinite key and child list",
            "82019f9f00581c07070707070707070707070707070707070707070707070707070707ff820500ff",
            ScriptAll(vec![ScriptPubkey([7; 28].into()), InvalidHereafter(0)]),
        ),
        (
            "indefinite key in a definite list",
            "8201829f00581c07070707070707070707070707070707070707070707070707070707ff820500",
            ScriptAll(vec![ScriptPubkey([7; 28].into()), InvalidHereafter(0)]),
        ),
    ];

    for (name, wire, expected) in cases {
        assert_eq!(decode_all(wire), expected, "{name}");
        assert_eq!(decode_in_reply(wire), expected, "{name}, in a reply");
    }
}

#[test]
fn an_indefinite_node_encodes_with_a_definite_length() {
    let script = decode_all("9f019f9f0400ff9f0500ffffff");
    assert_eq!(
        hex::encode(minicbor::to_vec(&script).unwrap()),
        "820182820400820500"
    );
}

/// The ledger refuses a node with elements past its variant's fields. This
/// decoder skips them, as `pallas-primitives` does.
#[test]
fn elements_past_a_nodes_fields_are_skipped() {
    for wire in [
        "82018283040000820500",
        "8201829f040000ff820500",
        "8201829f0400820501ff820500",
        "9f0182820400820500820501ff",
        "83018282040082050000",
    ] {
        assert_eq!(decode_all(wire), ScriptAll(conditions()), "{wire}");
        assert_eq!(decode_in_reply(wire), ScriptAll(conditions()), "{wire}");
    }
}

#[test]
fn an_indefinite_node_short_of_its_fields_or_break_is_refused() {
    for wire in ["9fff", "9f04ff", "9f01ff", "9f0301ff", "9f0400", "9f0180"] {
        let bytes = hex::decode(wire).unwrap();
        assert!(minicbor::decode::<NativeScript>(&bytes).is_err(), "{wire}");
    }
}

#[test]
fn a_definite_length_shorter_than_the_fields_is_accepted() {
    assert_eq!(decode_all("810400"), InvalidBefore(0));
}

#[test]
fn a_definite_length_past_the_end_of_input_is_refused() {
    assert!(minicbor::decode::<NativeScript>(&[0x83, 0x04, 0x00]).is_err());
}
