use std::{collections::BTreeMap, ops::Deref};

use prost_types::FieldMask;

use pallas_codec::{
    minicbor::{self, to_vec},
    utils::KeepRaw,
};
use pallas_traverse as trv;

use crate::LedgerContext;

mod ratio;

pub use utxorpc_spec_v1::utxorpc::v1 as spec;

#[derive(Default, Clone)]
pub struct Mapper<C: LedgerContext> {
    pub(crate) ledger: Option<C>,
    pub(crate) _mask: FieldMask,
    pub(crate) omit_absent_datums: bool,
}

impl<C: LedgerContext> Mapper<C> {
    pub fn new(ledger: C) -> Self {
        Self {
            ledger: Some(ledger),
            _mask: FieldMask { paths: vec![] },
            omit_absent_datums: false,
        }
    }

    /// Creates a clone of this mapper using a custom field mask
    pub fn masked(&self, mask: FieldMask) -> Self {
        Self {
            ledger: self.ledger.clone(),
            _mask: mask,
            omit_absent_datums: self.omit_absent_datums,
        }
    }

    /// Leaves `TxOutput.datum` unset on outputs with no datum.
    pub fn omit_absent_datums(mut self) -> Self {
        self.omit_absent_datums = true;
        self
    }
}

crate::shared::impl_cardano_mapper_shared!(utxorpc_spec_v1::utxorpc::v1::cardano);
crate::since_v1beta::impl_cardano_mapper_since_v1beta!();

/// The message this schema maps a protocol parameter update to.
type ParamUpdate = u5c::PParamsUpdate;

/// The value this schema's update message holds for a scalar key, absent when the update leaves the key unset.
fn update_scalar<T>(value: Option<T>) -> Option<T> {
    value
}

/// The schema's ratio for a ledger ratio, the nearest one that fits when either field is too wide.
fn rational_number_to_u5c(value: pallas_primitives::RationalNumber) -> u5c::RationalNumber {
    let (numerator, denominator) = (value.numerator, value.denominator);
    let (numerator, denominator) = match (i32::try_from(numerator), u32::try_from(denominator)) {
        (Ok(numerator), Ok(denominator)) => (numerator, denominator),
        // A zero denominator names no finite value, so the pair maps to its lowest terms.
        _ if denominator == 0 => (1, 0),
        _ => {
            let (numerator, denominator) =
                ratio::nearest_ratio(numerator, denominator, i32::MAX as u32, u32::MAX);
            (numerator as i32, denominator)
        }
    };

    u5c::RationalNumber {
        numerator,
        denominator,
    }
}

/// The schema's integer for a Plutus integer, as big endian magnitude bytes when it is outside `i64`.
fn map_plutus_int(n: i128) -> u5c::big_int::BigInt {
    // A CBOR integer outside i64 has a magnitude of exactly eight bytes.
    if let Ok(n) = i64::try_from(n) {
        u5c::big_int::BigInt::Int(n)
    } else if n > 0 {
        u5c::big_int::BigInt::BigUInt(n.to_be_bytes()[8..].to_vec().into())
    } else {
        u5c::big_int::BigInt::BigNInt((-1 - n).to_be_bytes()[8..].to_vec().into())
    }
}

/// The schema's metadatum member for a metadata integer, absent when the integer is outside `i64`.
fn map_metadatum_int(n: i128) -> Option<u5c::metadatum::Metadatum> {
    i64::try_from(n).ok().map(u5c::metadatum::Metadatum::Int)
}

/// The original CBOR this schema maps for a datum a transaction witnesses by hash.
fn witnessed_datum_cbor(raw: &[u8]) -> Option<Vec<u8>> {
    Some(raw.to_vec())
}

/// The original CBOR this schema maps for a redeemer of `tx`.
fn redeemer_cbor(x: &trv::MultiEraRedeemer, tx: &trv::MultiEraTx) -> Vec<u8> {
    let key = |r: &trv::MultiEraRedeemer| (r.multi_era_tag(), r.index());
    let (_, cbor) = redeemers_with_cbor(tx)
        .into_iter()
        .find(|(r, _)| key(r) == key(x))
        .expect("the redeemer is one of the transaction");
    cbor
}

/// The redeemers of `tx`, each with the original CBOR this schema maps for it.
fn redeemers_with_cbor<'a>(tx: &'a trv::MultiEraTx) -> Vec<(trv::MultiEraRedeemer<'a>, Vec<u8>)> {
    let field = match tx {
        trv::MultiEraTx::AlonzoCompatible(t, _) => redeemers_field(&t.transaction_witness_set),
        trv::MultiEraTx::Babbage(t) => redeemers_field(&t.transaction_witness_set),
        trv::MultiEraTx::Conway(t) => to_vec(&t.transaction_witness_set.redeemer).ok(),
        trv::MultiEraTx::Dijkstra(t) => to_vec(&t.transaction_witness_set.redeemer).ok(),
        trv::MultiEraTx::DijkstraSub(t, _) => to_vec(&t.transaction_witness_set.redeemer).ok(),
        _ => None,
    };
    let mut cbors = field
        .and_then(|x| split_redeemers(&x))
        .unwrap_or_default()
        .into_iter();

    tx.redeemers()
        .into_iter()
        .map(|x| {
            let cbor = cbors.next();
            (x, cbor.expect("the redeemers field holds each redeemer"))
        })
        .collect()
}

/// The redeemers field of a witness set before Conway.
#[derive(minicbor::Decode)]
#[cbor(map)]
struct RedeemersField<'b> {
    #[b(5)]
    redeemers: Option<KeepRaw<'b, Vec<pallas_primitives::alonzo::Redeemer>>>,
}

/// The original CBOR of the redeemers field of a witness set before Conway.
fn redeemers_field(witness_set: &impl minicbor::Encode<()>) -> Option<Vec<u8>> {
    let witness_set = to_vec(witness_set).ok()?;
    let field: RedeemersField = minicbor::decode(&witness_set).ok()?;
    Some(field.redeemers?.raw_cbor().to_vec())
}

/// The CBOR of each redeemer of a redeemers field in the order it decodes to, with a map entry's key and value bytes in a two element array.
fn split_redeemers(field: &[u8]) -> Option<Vec<Vec<u8>>> {
    use pallas_primitives::{
        conway::Redeemer,
        dijkstra::{RedeemersKey, RedeemersValue},
    };

    if let Ok(list) = minicbor::decode::<Vec<KeepRaw<Redeemer>>>(field) {
        return Some(list.iter().map(|x| x.raw_cbor().to_vec()).collect());
    }

    let map = minicbor::Decoder::new(field)
        .map_iter::<KeepRaw<RedeemersKey>, KeepRaw<RedeemersValue>>()
        .ok()?
        .map(|entry| {
            let (k, v) = entry?;
            let cbor = [&[0x82], k.raw_cbor(), v.raw_cbor()].concat();
            Ok((k.unwrap(), cbor))
        })
        .collect::<Result<BTreeMap<_, _>, minicbor::decode::Error>>()
        .ok()?;
    Some(map.into_values().collect())
}

/// The withdrawals of a transaction in the order the ledger indexes their redeemers.
fn withdrawals_in_ledger_order<'a>(tx: &'a trv::MultiEraTx) -> Vec<(&'a [u8], u64)> {
    let mut withdrawals = tx.withdrawals_sorted_set();
    withdrawals.sort_by(|(a, _), (b, _)| trv::withdrawals::cmp_reward_accounts(a, b));
    withdrawals
}

/// A key hash as a key credential.
fn map_key_hash(x: &pallas_primitives::AddrKeyhash) -> u5c::StakeCredential {
    map_credential(&pallas_primitives::StakeCredential::AddrKeyhash(*x))
}

/// The credentials at body key 14, which hold key hashes before Dijkstra.
fn map_signers(x: &trv::MultiEraSigners) -> Vec<u5c::StakeCredential> {
    if let Some(x) = x.as_alonzo() {
        return x.iter().map(map_key_hash).collect();
    }

    vec![]
}

/// The fields a sub transaction shares, which this schema defines as `Tx.common`.
#[cfg(test)]
fn common(tx: &u5c::Tx) -> &u5c::TxCommon {
    tx.common
        .as_ref()
        .expect("a mapped transaction has `common`")
}

/// The mutable fields a sub transaction shares, which this schema defines as `Tx.common`.
#[cfg(test)]
fn common_mut(tx: &mut u5c::Tx) -> &mut u5c::TxCommon {
    tx.common
        .as_mut()
        .expect("a mapped transaction has `common`")
}

impl<C: LedgerContext> Mapper<C> {
    pub fn map_tx(&self, tx: &trv::MultiEraTx) -> u5c::Tx {
        let resolved = self.resolve(tx);

        u5c::Tx {
            common: Some(self.map_tx_common(tx, &resolved)),
            collateral: self.map_collateral(tx, &resolved),
            fee: tx.fee().and_then(u64_to_bigint),
            successful: tx.is_valid(),
            ..Default::default()
        }
    }

    /// Looks up the outputs a transaction's inputs, collateral and reference inputs name.
    fn resolve(&self, tx: &trv::MultiEraTx) -> Option<crate::UtxoMap> {
        self.ledger.as_ref().and_then(|ctx| {
            let to_resolve = self.find_related_inputs(tx);
            ctx.get_utxos(to_resolve.as_slice())
        })
    }

    /// Maps the fields a transaction shares with a sub transaction.
    fn map_tx_common(
        &self,
        tx: &trv::MultiEraTx,
        resolved: &Option<crate::UtxoMap>,
    ) -> u5c::TxCommon {
        let start = tx.validity_start();
        let ttl = tx.ttl();

        let redeemers: Vec<_> = redeemers_with_cbor(tx)
            .into_iter()
            .map(|(x, cbor)| self.map_redeemer_with_cbor(&x, cbor))
            .collect();
        let redeemer = |purpose: u5c::RedeemerPurpose, order: usize| {
            redeemers
                .iter()
                .find(|x| x.purpose == purpose as i32 && x.index == order as u32)
                .cloned()
        };

        u5c::TxCommon {
            hash: tx.hash().to_vec().into(),
            inputs: tx
                .inputs_sorted_set()
                .iter()
                .enumerate()
                .map(|(order, x)| {
                    let redeemer = redeemer(u5c::RedeemerPurpose::Spend, order);
                    self.input(x, resolved, tx, redeemer)
                })
                .collect(),
            outputs: tx
                .outputs()
                .iter()
                .map(|x| self.map_tx_output(x, Some(tx)))
                .collect(),
            certificates: tx
                .certs()
                .iter()
                .enumerate()
                .filter_map(|(order, x)| {
                    self.certificate(x, redeemer(u5c::RedeemerPurpose::Cert, order))
                })
                .collect(),
            proposals: tx
                .gov_proposals()
                .iter()
                .map(|x| self.map_gov_proposal(x))
                .collect(),
            votes: self.map_votes(tx),
            withdrawals: withdrawals_in_ledger_order(tx)
                .iter()
                .enumerate()
                .map(|(order, x)| withdrawal(x, redeemer(u5c::RedeemerPurpose::Reward, order)))
                .collect(),
            mint: tx
                .mints_sorted_set()
                .iter()
                .map(|x| self.map_policy_assets(x))
                .collect(),
            reference_inputs: tx
                .reference_inputs()
                .iter()
                .map(|x| self.map_tx_reference_input(x, resolved, tx))
                .collect(),
            witnesses: u5c::WitnessSet {
                vkeywitness: tx
                    .vkey_witnesses()
                    .iter()
                    .map(|x| self.map_vkey_witness(x))
                    .collect(),
                script: self.collect_all_scripts(tx),
                plutus_datums: tx
                    .plutus_data()
                    .iter()
                    .map(|x| self.map_plutus_datum(x.deref()))
                    .collect(),
                redeemers,
                bootstrap_witnesses: tx
                    .bootstrap_witnesses()
                    .iter()
                    .map(|x| self.map_bootstrap_witness(x))
                    .collect(),
            }
            .into(),
            validity: (start.is_some() || ttl.is_some()).then_some(u5c::TxValidity { start, ttl }),
            auxiliary: tx.has_aux_data().then(|| u5c::AuxData {
                metadata: tx
                    .metadata()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|(l, d)| self.map_metadata(l, d))
                    .collect(),
                scripts: self.collect_all_aux_scripts(tx),
            }),
            auxiliary_data_hash: tx
                .auxiliary_data_hash()
                .map(|x| x.to_vec().into())
                .unwrap_or_default(),
            script_data_hash: tx
                .script_data_hash()
                .map(|x| x.to_vec().into())
                .unwrap_or_default(),
            network_id: tx.network_id().map(|x| u8::from(x) as u32),
            treasury_value: tx.treasury_value().and_then(u64_to_bigint),
            treasury_donation: tx.donation().and_then(u64_to_bigint),
            guards: map_signers(&tx.required_signers()),
            ..Default::default()
        }
    }

    /// Maps the collateral fields of a transaction, absent when its body has none of keys 13, 16 and 17.
    fn map_collateral(
        &self,
        tx: &trv::MultiEraTx,
        resolved: &Option<crate::UtxoMap>,
    ) -> Option<u5c::Collateral> {
        let collateral: Vec<_> = tx
            .collateral()
            .iter()
            .map(|x| self.map_tx_collateral(x, resolved, tx))
            .collect();
        let collateral_return = tx
            .collateral_return()
            .map(|x| self.map_tx_output(&x, Some(tx)));
        let total_collateral = tx.total_collateral().and_then(u64_to_bigint);

        if collateral.is_empty() && collateral_return.is_none() && total_collateral.is_none() {
            return None;
        }

        Some(u5c::Collateral {
            collateral,
            collateral_return,
            total_collateral,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn snapshot() {
        let cases = [(
            include_str!("../../../test_data/u5c1.block"),
            include_str!("../../../test_data/u5c_v1.json"),
            "u5c_v1.json",
        )];

        let mapper = Mapper::new(NoLedger);

        for (block_str, json_str, file) in cases {
            let cbor = hex::decode(block_str).unwrap();
            let block = trv::MultiEraBlock::decode(&cbor).unwrap();
            let current = serde_json::json!(mapper.map_block(&block));

            // Set REGENERATE_SNAPSHOTS=1 to overwrite the snapshot file in place.
            if std::env::var("REGENERATE_SNAPSHOTS").is_ok() {
                let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../test_data")
                    .join(file);
                std::fs::write(&path, serde_json::to_string_pretty(&current).unwrap()).unwrap();
                eprintln!("regenerated {}", path.display());
                continue;
            }

            let expected: serde_json::Value = serde_json::from_str(json_str).unwrap();

            assert_eq!(expected, current, "{file}")
        }
    }

    /// The optional fields of a mapped transaction, in the order the assertions name them.
    type OptionalFields = (
        Option<u5c::TxValidity>,
        bool,
        bool,
        Vec<u8>,
        Vec<u8>,
        Option<u32>,
        Option<u5c::BigInt>,
        Option<u5c::BigInt>,
    );

    /// Reads the optional fields of a mapped transaction.
    fn optional_fields(tx: &u5c::Tx) -> OptionalFields {
        let common = common(tx);
        (
            common.validity.clone(),
            common.auxiliary.is_some(),
            tx.collateral.is_some(),
            common.auxiliary_data_hash.to_vec(),
            common.script_data_hash.to_vec(),
            common.network_id,
            common.treasury_value.clone(),
            common.treasury_donation.clone(),
        )
    }

    #[test]
    fn a_transaction_without_optional_body_keys_maps_none_of_them() {
        let tx = conway_tx_with_certificate_redeemers();
        let mapped = Mapper::new(NoLedger).map_tx(&tx);

        assert_eq!(
            optional_fields(&mapped),
            (None, false, false, vec![], vec![], None, None, None),
            "a body without keys 3, 7, 8, 11, 13, 15, 21 and 22 and with nil auxiliary data maps none of them"
        );
    }

    #[test]
    fn a_transaction_maps_every_optional_body_key_it_carries() {
        let tx = conway_tx_with_optional_body_keys();
        let mapped = Mapper::new(NoLedger).map_tx(&tx);

        assert_eq!(
            optional_fields(&mapped),
            (
                Some(u5c::TxValidity {
                    start: Some(OPTIONAL_VALIDITY_START),
                    ttl: Some(OPTIONAL_TTL),
                }),
                true,
                true,
                OPTIONAL_AUX_DATA_HASH.to_vec(),
                OPTIONAL_SCRIPT_DATA_HASH.to_vec(),
                Some(OPTIONAL_NETWORK_ID as u32),
                u64_to_bigint(OPTIONAL_TREASURY_VALUE),
                u64_to_bigint(OPTIONAL_DONATION),
            ),
            "each key the body writes maps to its field, the network id of 0 and the empty auxiliary data included"
        );
        assert_eq!(
            mapped.collateral.and_then(|x| x.total_collateral),
            u64_to_bigint(OPTIONAL_TOTAL_COLLATERAL),
        );
    }

    #[test]
    fn a_body_with_one_of_its_collateral_keys_maps_that_key() {
        let map = |key, value: String| {
            let tx = conway_tx_with_body_entries(&[(key, value)], "a0");
            let mapped = Mapper::new(NoLedger).map_tx(&tx).collateral?;
            let inputs: Vec<_> = mapped.collateral.iter().map(|x| x.output_index).collect();
            let returned = mapped.collateral_return.map(|x| x.coin);
            Some((inputs, returned, mapped.total_collateral))
        };

        assert_eq!(
            map(13, format!("d9010281825820{}07", hex::encode([0x1d; 32]))),
            Some((vec![7], None, None)),
            "collateral inputs alone"
        );
        assert_eq!(
            map(16, format!("a200581d60{}0118c8", hex::encode([0x1e; 28]))),
            Some((vec![], Some(u64_to_bigint(200)), None)),
            "a collateral return alone"
        );
        assert_eq!(
            map(17, "19012c".into()),
            Some((vec![], None, u64_to_bigint(300))),
            "a total collateral alone"
        );
    }

    #[test]
    fn collateral_and_reference_inputs_map_the_outputs_the_ledger_resolves_for_them() {
        let tx = conway_tx_with_body_entries(
            &[
                (13, format!("d9010281825820{}07", hex::encode([0x1d; 32]))),
                (18, format!("d9010281825820{}03", hex::encode([0x1f; 32]))),
            ],
            "a0",
        );
        let ledger = HeldOutputs(crate::UtxoMap::from([
            (input_ref(&tx.collateral()[0]), conway_output(2_000_000)),
            (
                input_ref(&tx.reference_inputs()[0]),
                conway_output(3_000_000),
            ),
        ]));
        let mapped = Mapper::new(ledger).map_tx(&tx);

        assert_eq!(
            (
                resolved_coins(&mapped.collateral.as_ref().unwrap().collateral),
                resolved_coins(&common(&mapped).reference_inputs),
            ),
            (
                vec![u64_to_bigint(2_000_000)],
                vec![u64_to_bigint(3_000_000)]
            ),
            "each collateral input and reference input maps the output the ledger holds for it"
        );
    }

    /// Reads the coin of the output each input given resolves to.
    fn resolved_coins(inputs: &[u5c::TxInput]) -> Vec<Option<u5c::BigInt>> {
        inputs
            .iter()
            .map(|x| x.as_output.as_ref().and_then(|x| x.coin.clone()))
            .collect()
    }

    /// The output reference an input names.
    fn input_ref(x: &trv::MultiEraInput) -> crate::TxoRef {
        (*x.hash(), x.index() as u32)
    }

    #[test]
    fn a_collateral_return_maps_the_datum_its_transaction_witnesses() {
        let datum = hex::decode("d8799f182aff").unwrap();
        let hash = pallas_crypto::hash::Hasher::<256>::hash(&datum);
        let tx = conway_tx_with_body_entries(
            &[(
                16,
                format!(
                    "a300581d60{}0118c80282005820{hash}",
                    hex::encode([0x1e; 28])
                ),
            )],
            &format!("a10481{}", hex::encode(&datum)),
        );
        let mapped = Mapper::new(NoLedger).map_tx(&tx);

        assert_eq!(
            mapped
                .collateral
                .and_then(|x| x.collateral_return?.datum?.original_cbor)
                .map(|x| x.to_vec()),
            Some(datum),
            "the datum hash of the collateral return maps the bytes the witness set holds for it"
        );
    }

    #[test]
    fn a_body_with_one_of_its_validity_keys_maps_that_bound() {
        let map = |key| {
            let tx = conway_tx_with_body_entries(&[(key, "1864".into())], "a0");
            common(&Mapper::new(NoLedger).map_tx(&tx)).validity.clone()
        };
        let (start, ttl) = (Some(100), Some(100));

        assert_eq!(map(8), Some(u5c::TxValidity { start, ttl: None }));
        assert_eq!(map(3), Some(u5c::TxValidity { start: None, ttl }));
    }

    #[test]
    fn an_update_maps_a_key_it_sets_to_zero_and_leaves_an_unset_key_absent() {
        // {3: 0, 4: 1100}, a zero max transaction size and a block header size.
        let update = conway_update(&[0xa2, 0x03, 0x00, 0x04, 0x19, 0x04, 0x4c]);
        let update = trv::MultiEraParamUpdate::Conway(Box::new(std::borrow::Cow::Owned(update)));
        let mapped = Mapper::new(NoLedger).map_pparams_update(&update);

        assert_eq!(
            (
                mapped.max_tx_size,
                mapped.max_block_header_size,
                mapped.max_block_body_size,
                mapped.max_value_size,
            ),
            (Some(0), Some(1_100), None, None),
            "a key the update sets is present even at zero while an unset key is absent"
        );
    }

    #[test]
    fn a_conway_body_without_required_signers_maps_no_guards() {
        let mapped = Mapper::new(NoLedger).map_tx(&conway_tx_with_certificate_redeemers());

        assert!(
            common(&mapped).guards.is_empty(),
            "a Conway body without key 14 maps to no guards"
        );
    }

    #[test]
    fn a_reward_redeemer_maps_to_the_withdrawal_the_ledger_indexes() {
        let mapped = Mapper::new(NoLedger).map_tx(&conway_tx_with_key_and_script_withdrawals());
        let redeemed = |account: [u8; 29]| {
            common(&mapped)
                .withdrawals
                .iter()
                .find(|x| x.reward_account.as_ref() == account)
                .map(|x| x.redeemer.is_some())
        };

        assert_eq!(
            (
                redeemed(SCRIPT_REWARD_ACCOUNT),
                redeemed(KEY_REWARD_ACCOUNT)
            ),
            (Some(true), Some(false)),
            "Reward index 0 is the script account, which the ledger orders before a key account of its network"
        );
    }

    #[test]
    fn conway_required_signers_map_to_key_credentials() {
        use u5c::stake_credential::StakeCredential;

        let key = |hash: [u8; 28]| u5c::StakeCredential {
            stake_credential: Some(StakeCredential::AddrKeyHash(hash.to_vec().into())),
        };
        let mapped = Mapper::new(NoLedger).map_tx(&conway_tx_with_required_signers());

        assert_eq!(
            common(&mapped).guards,
            vec![key(FIRST_REQUIRED_SIGNER), key(SECOND_REQUIRED_SIGNER)],
            "each required signer maps to a key credential of the guards, in body order"
        );
    }

    /// The `original_cbor` of the redeemer the input of `tx` maps with and of each redeemer its witness set maps to.
    fn redeemer_cbor_of(tx: &trv::MultiEraTx) -> (Option<Vec<u8>>, Vec<Vec<u8>>) {
        let mapper = Mapper::new(NoLedger);
        let mapped = mapper.map_tx(tx);
        let mapped = common(&mapped);

        assert_eq!(
            mapper.map_tx_input(&tx.inputs_sorted_set()[0], tx, 0, &None),
            mapped.inputs[0],
            "the input mapped alone has the redeemer it has in its transaction"
        );

        (
            mapped.inputs[0]
                .redeemer
                .as_ref()
                .map(|x| x.original_cbor.to_vec()),
            mapped
                .witnesses
                .iter()
                .flat_map(|x| x.redeemers.iter())
                .map(|x| x.original_cbor.to_vec())
                .collect(),
        )
    }

    #[test]
    fn a_listed_conway_redeemer_maps_the_bytes_its_witness_set_holds() {
        let witness_set = hex::decode("a10581840300182a820101").unwrap();

        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(trv::Era::Conway, &witness_set)),
            (None, vec![hex::decode("840300182a820101").unwrap()]),
            "a Reward redeemer in the list form maps the four element array it is written as"
        );
    }

    #[test]
    fn a_babbage_redeemer_maps_the_bytes_its_witness_set_holds() {
        let witness_set = hex::decode("a10581840000182a82180101").unwrap();
        let written = hex::decode("840000182a82180101").unwrap();

        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(trv::Era::Babbage, &witness_set)),
            (Some(written.clone()), vec![written]),
            "a Spend redeemer with a two byte memory count maps the bytes it is written as"
        );
    }

    #[test]
    fn an_alonzo_redeemer_maps_the_bytes_its_witness_set_holds() {
        let witness_set = hex::decode("a10581840000182a82180101").unwrap();
        let written = hex::decode("840000182a82180101").unwrap();

        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(trv::Era::Alonzo, &witness_set)),
            (Some(written.clone()), vec![written])
        );
    }

    #[test]
    fn redeemers_of_an_indefinite_length_field_map_the_bytes_their_witness_set_holds() {
        let cbor = |x: &str| hex::decode(x).unwrap();
        let listed = cbor("840000182a82180101");
        let entry = cbor("8282000082182a82180101");

        for era in [trv::Era::Babbage, trv::Era::Conway] {
            assert_eq!(
                redeemer_cbor_of(&tx_with_witness_set(
                    era,
                    &cbor("a1059f840000182a82180101ff")
                )),
                (Some(listed.clone()), vec![listed.clone()]),
                "in {era}, a list"
            );
        }
        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(
                trv::Era::Conway,
                &cbor("a105bf82000082182a82180101ff")
            )),
            (Some(entry.clone()), vec![entry]),
            "a map entry"
        );
    }

    #[test]
    fn a_sub_transaction_redeemer_maps_its_key_and_value_bytes_as_a_pair() {
        let witness_set = hex::decode("a105a182000082182a82180101").unwrap();
        let written = hex::decode("8282000082182a82180101").unwrap();
        let tx = dijkstra_tx_with_sub_witness_set(&witness_set);

        assert_eq!(
            redeemer_cbor_of(&tx.sub_transactions()[0]),
            (Some(written.clone()), vec![written])
        );
    }

    /// A Conway transaction with one input, two certificates, two withdrawals and the hex CBOR witness set given.
    fn tx_with_two_certificates_and_withdrawals(witness_set: &str) -> trv::MultiEraTx<'static> {
        let deregistration = |fill| format!("82018200581c{}", hex::encode([fill; 28]));
        let withdrawal = |account: [u8; 29]| format!("581d{}0a", hex::encode(account));

        conway_tx_with_body_entries(
            &[
                (4, format!("82{}{}", deregistration(1), deregistration(2))),
                (
                    5,
                    format!(
                        "a2{}{}",
                        withdrawal(KEY_REWARD_ACCOUNT),
                        withdrawal(SCRIPT_REWARD_ACCOUNT)
                    ),
                ),
            ],
            witness_set,
        )
    }

    #[test]
    fn redeemers_that_differ_in_purpose_or_index_alone_map_their_own_bytes() {
        // The key of each redeemer with the integer 0 and the units [1, 1] in a different encoding for each.
        let redeemers = [
            ("0301", "00821a0000000101"),
            ("0300", "008219000101"),
            ("0201", "0082180101"),
            ("0200", "00820101"),
            ("0000", "1800820101"),
        ];
        let join = |entry: fn((&str, &str)) -> String| redeemers.map(entry).concat();
        let forms = [
            (
                format!("a10585{}", join(|(k, v)| format!("84{k}{v}"))),
                redeemers.map(|(k, v)| format!("84{k}{v}")),
            ),
            (
                format!("a105a5{}", join(|(k, v)| format!("82{k}82{v}"))),
                redeemers.map(|(k, v)| format!("8282{k}82{v}")),
            ),
        ];

        for (witness_set, [reward_1, reward_0, cert_1, cert_0, spend_0]) in forms {
            let tx = tx_with_two_certificates_and_withdrawals(&witness_set);
            let mapper = Mapper::new(NoLedger);
            let mapped = mapper.map_tx(&tx);
            let mapped = common(&mapped);
            let cbor = |x: Option<u5c::Redeemer>| x.map(|x| hex::encode(x.original_cbor));
            let expected = [spend_0, cert_0, cert_1, reward_0, reward_1].map(Some);

            assert_eq!(
                [
                    cbor(mapped.inputs[0].redeemer.clone()),
                    cbor(mapped.certificates[0].redeemer.clone()),
                    cbor(mapped.certificates[1].redeemer.clone()),
                    cbor(mapped.withdrawals[0].redeemer.clone()),
                    cbor(mapped.withdrawals[1].redeemer.clone()),
                ],
                expected,
                "the items of the transaction with witness set {witness_set}"
            );

            let input = &tx.inputs_sorted_set()[0];
            let cert = |order: u32| {
                let cert = mapper.map_cert(&tx.certs()[order as usize], &tx, order);
                cbor(cert.and_then(|x| x.redeemer))
            };
            let withdrawal = |order: u32| {
                let withdrawal = withdrawals_in_ledger_order(&tx)[order as usize];
                cbor(mapper.map_withdrawals(&withdrawal, &tx, order).redeemer)
            };

            assert_eq!(
                [
                    cbor(mapper.map_tx_input(input, &tx, 0, &None).redeemer),
                    cert(0),
                    cert(1),
                    withdrawal(0),
                    withdrawal(1),
                ],
                expected,
                "each item mapped alone, with witness set {witness_set}"
            );
        }
    }

    #[test]
    fn a_redeemer_written_twice_maps_the_bytes_of_each_one_the_decoder_keeps() {
        let cbor = |x: &str| hex::decode(x).unwrap();
        // The units [42, 1] in two encodings.
        let (first, second) = ("82182a01", "8219002a01");

        let list = format!("a1058284000000{first}84000000{second}");
        let listed = [first, second].map(|units| cbor(&format!("84000000{units}")));
        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(trv::Era::Conway, &cbor(&list))),
            (Some(listed[0].clone()), listed.to_vec()),
            "a list keeps both entries and pairs the input with the first"
        );

        let map = format!("a105a28200008200{first}8200008200{second}");
        let kept = cbor(&format!("828200008200{second}"));
        assert_eq!(
            redeemer_cbor_of(&tx_with_witness_set(trv::Era::Conway, &cbor(&map))),
            (Some(kept.clone()), vec![kept]),
            "a map keeps the last value of a repeated key"
        );
    }

    #[test]
    fn each_redeemer_maps_to_the_item_of_its_purpose_and_index() {
        let tx = tx_with_two_certificates_and_withdrawals(
            // {5: {[0, 0]: [0, [1, 0]], [2, 1]: [0, [2, 0]], [3, 0]: [0, [3, 0]]}}
            "a105a382000082008201008202018200820200820300\
             8200820300",
        );
        let mapper = Mapper::new(NoLedger);
        let mapped = mapper.map_tx(&tx);
        let mapped = common(&mapped);
        let memory = |x: &Option<u5c::Redeemer>| Some(x.as_ref()?.ex_units.as_ref()?.memory);

        assert_eq!(
            (
                mapped.inputs.iter().map(|x| memory(&x.redeemer)).collect(),
                mapped
                    .certificates
                    .iter()
                    .map(|x| memory(&x.redeemer))
                    .collect(),
                mapped
                    .withdrawals
                    .iter()
                    .map(|x| memory(&x.redeemer))
                    .collect(),
            ),
            (vec![Some(1)], vec![None, Some(2)], vec![Some(3), None]),
            "the Spend, Cert and Reward redeemers map to input 0, certificate 1 and withdrawal 0"
        );
        assert_eq!(
            (
                mapped.inputs.clone(),
                mapped.certificates.clone(),
                mapped.withdrawals.clone(),
            ),
            (
                vec![mapper.map_tx_input(&tx.inputs_sorted_set()[0], &tx, 0, &None)],
                (0..)
                    .zip(tx.certs())
                    .filter_map(|(order, x)| mapper.map_cert(&x, &tx, order))
                    .collect(),
                (0..)
                    .zip(withdrawals_in_ledger_order(&tx))
                    .map(|(order, x)| mapper.map_withdrawals(&x, &tx, order))
                    .collect(),
            ),
            "the mapper of one item gives the same message as the mapper of the transaction"
        );
    }

    #[test]
    fn a_babbage_redeemer_maps_the_bytes_of_the_redeemers_field_the_decoder_keeps() {
        let cases = [
            (
                "a320000581840000182a8201010581840000182b82180101",
                "840000182b82180101",
                "beside a key of -1, the second of two redeemers fields is the one decoded and mapped",
            ),
            (
                "a20581840000182a821801010581840900",
                "840000182a82180101",
                "the first of two redeemers fields is decoded and mapped when the second has an unknown purpose",
            ),
        ];

        for (witness_set, written, case) in cases {
            let witness_set = hex::decode(witness_set).unwrap();
            let written = hex::decode(written).unwrap();

            assert_eq!(
                redeemer_cbor_of(&tx_with_witness_set(trv::Era::Babbage, &witness_set)),
                (Some(written.clone()), vec![written]),
                "{case}"
            );
        }
    }

    #[test]
    fn a_redeemer_map_entry_maps_its_key_and_value_bytes_as_a_pair() {
        let witness_set = hex::decode("a105a282000082182a8218010182010082182a820101").unwrap();
        let spend = hex::decode("8282000082182a82180101").unwrap();
        let mint = hex::decode("8282010082182a820101").unwrap();

        for era in [trv::Era::Conway, trv::Era::Dijkstra] {
            assert_eq!(
                redeemer_cbor_of(&tx_with_witness_set(era, &witness_set)),
                (Some(spend.clone()), vec![spend.clone(), mint.clone()]),
                "in {era}, each entry maps its own key and value bytes, the Spend entry with its two byte memory count"
            );
        }
    }

    #[test]
    fn a_datum_hash_its_transaction_witnesses_maps_the_witnessed_cbor() {
        let cbor = hex::decode(include_str!("../../../test_data/u5c1.block")).unwrap();
        let block = trv::MultiEraBlock::decode(&cbor).unwrap();
        let tx = &block.txs()[2];
        let output = &tx.outputs()[0];
        let mapper = Mapper::new(NoLedger);

        let resolved = mapper.map_tx_output(output, Some(tx)).datum.unwrap();
        let unresolved = mapper.map_tx_output(output, None).datum.unwrap();

        let witnessed = resolved.original_cbor.as_deref().unwrap();
        assert_eq!(
            pallas_crypto::hash::Hasher::<256>::hash(witnessed).to_vec(),
            resolved.hash.to_vec()
        );
        assert_eq!(unresolved.original_cbor, None);
    }

    #[test]
    fn plutus_integers_beyond_i64_map_to_big_int_bytes() {
        use pallas_primitives::alonzo::BigInt;
        use u5c::big_int::BigInt::{BigNInt, BigUInt, Int};

        let mapper = Mapper::new(NoLedger);
        let map = |n: i128| {
            let x = BigInt::Int(pallas_primitives::Int::try_from(n).unwrap());
            mapper.map_plutus_bigint(&x).big_int.unwrap()
        };
        let top = [0x80, 0, 0, 0, 0, 0, 0, 0];

        assert_eq!(map(i64::MAX.into()), Int(i64::MAX));
        assert_eq!(map(i64::MIN.into()), Int(i64::MIN));
        assert_eq!(map(1 << 63), BigUInt(top.to_vec().into()));
        assert_eq!(map((1 << 64) - 1), BigUInt(vec![0xff; 8].into()));
        assert_eq!(map(-(1 << 63) - 1), BigNInt(top.to_vec().into()));
        assert_eq!(map(-(1 << 64)), BigNInt(vec![0xff; 8].into()));
    }

    #[test]
    fn a_metadata_integer_beyond_i64_maps_to_no_member() {
        use pallas_primitives::alonzo::Metadatum;
        use u5c::metadatum::Metadatum::Int;

        let map = |n: i128| {
            let x = Metadatum::Int(pallas_primitives::Int::try_from(n).unwrap());
            Mapper::<NoLedger>::map_metadatum(&x).metadatum
        };

        assert_eq!(map(i64::MAX.into()), Some(Int(i64::MAX)));
        assert_eq!(map(i64::MIN.into()), Some(Int(i64::MIN)));
        assert_eq!(map(1 << 63), None);
        assert_eq!(map(-(1 << 63) - 1), None);
        assert_eq!(map((1 << 64) - 1), None);
        assert_eq!(map(-(1 << 64)), None);
    }

    #[test]
    fn rationals_wider_than_32_bits_map_to_the_nearest_value() {
        let map = |numerator, denominator| {
            let x = rational_number_to_u5c(pallas_primitives::RationalNumber {
                numerator,
                denominator,
            });
            (x.numerator, x.denominator)
        };
        let wide = 0xffff_ffff_ffff_fc17;

        assert_eq!(map(wide, wide), (1, 1));
        assert_eq!(map(3 << 32, 4 << 32), (3, 4));
        assert_eq!(map(3_000_000_000, 4_000_000_000), (3, 4));
        assert_eq!(map(3, (1 << 33) + 1), (1, 2_863_311_531));
        assert_eq!(map(2, 4), (2, 4));
        assert_eq!(
            map((1 << 63) + 1, 10_000_000_000_000_000_000),
            (823_865_382, 893_236_637)
        );
        assert_eq!(map(5_000_000_000, 7), (2_142_857_143, 3));
        assert_eq!(
            map(1 << 40, 847_288_609_443),
            (2_012_878_384, 1_551_133_143)
        );
        assert_eq!(map(u64::MAX, 1), (i32::MAX, 1));
        assert_eq!(map(1, u64::MAX), (0, 1));
        assert_eq!(map(1, 2 * u64::from(u32::MAX)), (0, 1));
        assert_eq!(map(u64::MAX, 0), (1, 0));
        assert_eq!(map(5, 0), (5, 0));

        let margin = format!(
            "8a03581c{}5820{}0000d81e821bfffffffffffffc171bfffffffffffffc17581de0{}8080f6",
            "00".repeat(28),
            "00".repeat(32),
            "00".repeat(28)
        );
        let margin = hex::decode(margin).unwrap();
        let block = hex::decode(include_str!("../../../test_data/u5c1.block")).unwrap();
        let block = trv::MultiEraBlock::decode(&block).unwrap();
        let tx = &block.txs()[0];
        let mapper = Mapper::new(NoLedger);
        let alonzo: pallas_primitives::alonzo::Certificate =
            pallas_codec::minicbor::decode(&margin).unwrap();
        let conway: pallas_primitives::conway::Certificate =
            pallas_codec::minicbor::decode(&margin).unwrap();

        for cert in [
            trv::MultiEraCert::AlonzoCompatible(Box::new(std::borrow::Cow::Owned(alonzo))),
            trv::MultiEraCert::Conway(Box::new(std::borrow::Cow::Owned(conway))),
        ] {
            let mapped = mapper.map_cert(&cert, tx, 0).unwrap();
            let Some(u5c::certificate::Certificate::PoolRegistration(pool)) = mapped.certificate
            else {
                panic!("not a pool registration: {mapped:?}");
            };
            let margin = pool.margin.unwrap();
            assert_eq!((margin.numerator, margin.denominator), (1, 1));
        }
    }
}
