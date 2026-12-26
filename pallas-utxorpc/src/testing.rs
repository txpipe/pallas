//! Transaction builders for the schema test modules.

use pallas_codec::minicbor::{self, data::Tag};
use pallas_traverse as trv;

use crate::{LedgerContext, TxoRef, UtxoMap};

/// A mapper context that resolves no output.
#[derive(Clone)]
pub struct NoLedger;

impl LedgerContext for NoLedger {
    fn get_utxos(&self, _refs: &[TxoRef]) -> Option<UtxoMap> {
        None
    }

    fn get_slot_timestamp(&self, _slot: u64) -> Option<u64> {
        None
    }
}

/// A mapper context that resolves the outputs it holds and no others.
#[derive(Clone)]
pub struct HeldOutputs(pub UtxoMap);

impl LedgerContext for HeldOutputs {
    fn get_utxos(&self, refs: &[TxoRef]) -> Option<UtxoMap> {
        Some(
            refs.iter()
                .filter_map(|x| self.0.get_key_value(x))
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
        )
    }

    fn get_slot_timestamp(&self, _slot: u64) -> Option<u64> {
        None
    }
}

/// A Conway output that pays the coin given to an enterprise testnet address.
pub fn conway_output(coin: u64) -> crate::EraCbor {
    let mut address = [0x41; 29];
    address[0] = 0x60;

    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(2).unwrap();
    e.bytes(&address).unwrap();
    e.u64(coin).unwrap();

    (trv::Era::Conway, e.into_writer())
}

/// The Conway redeemer tag of a certificate's redeemer.
const CERTIFICATE_REDEEMER_TAG: u8 = 2;

/// The Conway redeemer tag of a withdrawal's redeemer.
const REWARD_REDEEMER_TAG: u8 = 3;

/// A Conway transaction with a redeemer for the certificate at each of positions 0 and 1.
pub fn conway_tx_with_certificate_redeemers() -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    // One input, no outputs, a fee.
    e.map(3).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x11; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();

    // The redeemer map, keyed by purpose and position.
    e.map(1).unwrap();
    e.u8(5).unwrap();
    e.map(2).unwrap();
    for (order, memory, steps) in [(0u32, 1_000u64, 2_000u64), (1, 3_000, 4_000)] {
        e.array(2).unwrap();
        e.u8(CERTIFICATE_REDEEMER_TAG).unwrap();
        e.u32(order).unwrap();

        e.array(2).unwrap();
        e.tag(Tag::new(121)).unwrap();
        e.array(0).unwrap();
        e.array(2).unwrap();
        e.u64(memory).unwrap();
        e.u64(steps).unwrap();
    }

    e.bool(true).unwrap();
    e.null().unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Conway, cbor).unwrap()
}

/// The testnet reward account of a key credential that `conway_tx_with_key_and_script_withdrawals` withdraws from.
pub const KEY_REWARD_ACCOUNT: [u8; 29] = reward_account(0x01);

/// The testnet reward account of a script credential that `conway_tx_with_key_and_script_withdrawals` withdraws from.
pub const SCRIPT_REWARD_ACCOUNT: [u8; 29] = {
    let mut account = reward_account(0x02);
    account[0] = 0xf0;
    account
};

/// A Conway transaction that withdraws from a key and a script reward account and has one Reward redeemer at index 0.
pub fn conway_tx_with_key_and_script_withdrawals() -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(4).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x11; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();
    e.u8(5).unwrap();
    e.map(2).unwrap();
    for account in [KEY_REWARD_ACCOUNT, SCRIPT_REWARD_ACCOUNT] {
        e.bytes(&account).unwrap();
        e.u32(10).unwrap();
    }

    e.map(1).unwrap();
    e.u8(5).unwrap();
    e.map(1).unwrap();
    e.array(2).unwrap();
    e.u8(REWARD_REDEEMER_TAG).unwrap();
    e.u32(0).unwrap();
    e.array(2).unwrap();
    e.tag(Tag::new(121)).unwrap();
    e.array(0).unwrap();
    e.array(2).unwrap();
    e.u64(1_000).unwrap();
    e.u64(2_000).unwrap();

    e.bool(true).unwrap();
    e.null().unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Conway, cbor).unwrap()
}

/// The ttl `conway_tx_with_optional_body_keys` writes at body key 3.
pub const OPTIONAL_TTL: u64 = 900;

/// The auxiliary data hash `conway_tx_with_optional_body_keys` writes at body key 7.
pub const OPTIONAL_AUX_DATA_HASH: [u8; 32] = [0x21; 32];

/// The validity start `conway_tx_with_optional_body_keys` writes at body key 8.
pub const OPTIONAL_VALIDITY_START: u64 = 100;

/// The script data hash `conway_tx_with_optional_body_keys` writes at body key 11.
pub const OPTIONAL_SCRIPT_DATA_HASH: [u8; 32] = [0x22; 32];

/// The network id `conway_tx_with_optional_body_keys` writes at body key 15.
pub const OPTIONAL_NETWORK_ID: u8 = 0;

/// The total collateral `conway_tx_with_optional_body_keys` writes at body key 17.
pub const OPTIONAL_TOTAL_COLLATERAL: u64 = 5_000;

/// The treasury value `conway_tx_with_optional_body_keys` writes at body key 21.
pub const OPTIONAL_TREASURY_VALUE: u64 = 7_000;

/// The treasury donation `conway_tx_with_optional_body_keys` writes at body key 22.
pub const OPTIONAL_DONATION: u64 = 50;

/// A Conway transaction whose body writes keys 3, 7, 8, 11, 13, 15, 17, 21 and 22 and whose auxiliary data is an empty metadata map.
pub fn conway_tx_with_optional_body_keys() -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(12).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x11; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();
    e.u8(3).unwrap();
    e.u64(OPTIONAL_TTL).unwrap();
    e.u8(7).unwrap();
    e.bytes(&OPTIONAL_AUX_DATA_HASH).unwrap();
    e.u8(8).unwrap();
    e.u64(OPTIONAL_VALIDITY_START).unwrap();
    e.u8(11).unwrap();
    e.bytes(&OPTIONAL_SCRIPT_DATA_HASH).unwrap();
    e.u8(13).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x12; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(15).unwrap();
    e.u8(OPTIONAL_NETWORK_ID).unwrap();
    e.u8(17).unwrap();
    e.u64(OPTIONAL_TOTAL_COLLATERAL).unwrap();
    e.u8(21).unwrap();
    e.u64(OPTIONAL_TREASURY_VALUE).unwrap();
    e.u8(22).unwrap();
    e.u64(OPTIONAL_DONATION).unwrap();

    e.map(0).unwrap();
    e.bool(true).unwrap();
    e.map(0).unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Conway, cbor).unwrap()
}

/// The first key hash of the required signers in `conway_tx_with_required_signers`.
pub const FIRST_REQUIRED_SIGNER: [u8; 28] = [0x41; 28];

/// The second key hash of the required signers in `conway_tx_with_required_signers`.
pub const SECOND_REQUIRED_SIGNER: [u8; 28] = [0x42; 28];

/// A Conway transaction whose body requires two signers.
pub fn conway_tx_with_required_signers() -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(4).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x12; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();
    e.u8(14).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(2).unwrap();
    e.bytes(&FIRST_REQUIRED_SIGNER).unwrap();
    e.bytes(&SECOND_REQUIRED_SIGNER).unwrap();

    e.map(0).unwrap();
    e.bool(true).unwrap();
    e.null().unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Conway, cbor).unwrap()
}

/// A testnet key reward account whose 28 credential bytes are all the byte given.
const fn reward_account(fill: u8) -> [u8; 29] {
    let mut account = [fill; 29];
    account[0] = 0xe0;
    account
}

/// The PlutusV2, PlutusV3 and PlutusV4 scripts in the auxiliary data of `dijkstra_tx_with_aux_plutus_scripts`.
pub const AUX_PLUTUS_SCRIPTS: [&[u8]; 3] = [&[0x42], &[0x43], &[0x44]];

/// The PlutusV2, PlutusV3 and PlutusV4 scripts in the auxiliary data of the sub transaction of `dijkstra_tx_with_aux_plutus_scripts`.
pub const SUB_AUX_PLUTUS_SCRIPTS: [&[u8]; 3] = [&[0x52], &[0x53], &[0x54]];

/// Writes post Alonzo auxiliary data holding the scripts given at keys 3, 4 and 5, PlutusV2 to PlutusV4.
fn write_aux_plutus_scripts(e: &mut minicbor::Encoder<Vec<u8>>, scripts: [&[u8]; 3]) {
    e.tag(Tag::new(259)).unwrap();
    e.map(3).unwrap();
    for (key, script) in [3u8, 4, 5].into_iter().zip(scripts) {
        e.u8(key).unwrap();
        e.array(1).unwrap();
        e.bytes(script).unwrap();
    }
}

/// A Dijkstra transaction whose auxiliary data holds `AUX_PLUTUS_SCRIPTS` and whose one sub transaction's auxiliary data holds `SUB_AUX_PLUTUS_SCRIPTS`.
pub fn dijkstra_tx_with_aux_plutus_scripts() -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(4).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x17; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();

    e.u8(23).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(3).unwrap();
    e.map(2).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x18; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.map(0).unwrap();
    write_aux_plutus_scripts(&mut e, SUB_AUX_PLUTUS_SCRIPTS);

    e.map(0).unwrap();
    write_aux_plutus_scripts(&mut e, AUX_PLUTUS_SCRIPTS);
    e.bool(true).unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Dijkstra, cbor).unwrap()
}

/// A transaction of `era` that spends one input and whose witness set is written as `witness_set`.
pub fn tx_with_witness_set(era: trv::Era, witness_set: &[u8]) -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(3).unwrap();
    e.u8(0).unwrap();
    if matches!(era, trv::Era::Conway | trv::Era::Dijkstra) {
        e.tag(Tag::new(258)).unwrap();
    }
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x19; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();

    e.writer_mut().extend_from_slice(witness_set);

    if matches!(era, trv::Era::Dijkstra) {
        e.null().unwrap();
        e.bool(true).unwrap();
    } else {
        e.bool(true).unwrap();
        e.null().unwrap();
    }

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(era, cbor).unwrap()
}

/// A Conway transaction that spends one input, writes the hex CBOR value given at each body key given after it, and has the hex CBOR witness set given.
pub fn conway_tx_with_body_entries(
    entries: &[(u8, String)],
    witness_set: &str,
) -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(3 + entries.len() as u64).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x1a; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();
    for (key, value) in entries {
        e.u8(*key).unwrap();
        e.writer_mut()
            .extend_from_slice(&hex::decode(value).unwrap());
    }

    e.writer_mut()
        .extend_from_slice(&hex::decode(witness_set).unwrap());
    e.bool(true).unwrap();
    e.null().unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Conway, cbor).unwrap()
}

/// A Dijkstra transaction whose one sub transaction has the witness set given.
pub fn dijkstra_tx_with_sub_witness_set(witness_set: &[u8]) -> trv::MultiEraTx<'static> {
    let mut e = minicbor::Encoder::new(Vec::new());
    e.array(4).unwrap();

    e.map(4).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x1b; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.u8(2).unwrap();
    e.u32(1_000).unwrap();

    e.u8(23).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(3).unwrap();
    e.map(2).unwrap();
    e.u8(0).unwrap();
    e.tag(Tag::new(258)).unwrap();
    e.array(1).unwrap();
    e.array(2).unwrap();
    e.bytes(&[0x1c; 32]).unwrap();
    e.u8(0).unwrap();
    e.u8(1).unwrap();
    e.array(0).unwrap();
    e.writer_mut().extend_from_slice(witness_set);
    e.null().unwrap();

    e.map(0).unwrap();
    e.null().unwrap();
    e.bool(true).unwrap();

    let cbor: &'static [u8] = Box::leak(e.into_writer().into_boxed_slice());
    trv::MultiEraTx::decode_for_era(trv::Era::Dijkstra, cbor).unwrap()
}

/// A Conway parameter update read from the CBOR map given.
pub fn conway_update(update_cbor: &[u8]) -> pallas_primitives::conway::ProtocolParamUpdate {
    minicbor::decode(update_cbor).expect("a parameter update map decodes")
}
