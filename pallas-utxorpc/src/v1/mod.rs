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

/// The u5c purpose of a guarding redeemer.
fn guarding_purpose() -> u5c::RedeemerPurpose {
    u5c::RedeemerPurpose::Guarding
}

/// The u5c member of a guard clause.
fn native_script_guard(
    x: &pallas_primitives::StakeCredential,
) -> Option<u5c::native_script::NativeScript> {
    Some(u5c::native_script::NativeScript::ScriptRequireGuard(
        map_credential(x),
    ))
}

/// Adds the pool BLS key to a pool registration certificate.
fn with_pool_bls_key(
    cert: Option<u5c::certificate::Certificate>,
    key: Option<&pallas_primitives::dijkstra::BlsKey>,
) -> Option<u5c::certificate::Certificate> {
    match cert {
        Some(u5c::certificate::Certificate::PoolRegistration(x)) => Some(
            u5c::certificate::Certificate::PoolRegistration(u5c::PoolRegistrationCert {
                bls_key: key.map(|k| u5c::PoolBlsKey {
                    bls_pubkey: k.bls_pubkey.to_vec().into(),
                    bls_possession_proof: k.bls_possession_proof.to_vec().into(),
                }),
                ..x
            }),
        ),
        other => other,
    }
}

/// Sets the fields of an update for the keys after 33 that the update proposes.
fn with_dijkstra_update(
    mut update: u5c::PParamsUpdate,
    x: &trv::MultiEraParamUpdate,
) -> u5c::PParamsUpdate {
    use pallas_codec::utils::Nullable;
    use u5c::max_pledge_leverage_update::Update;
    use u5c::peras_bootstrap_round_update::Update as PerasBootstrapRound;

    update.max_ref_script_size_per_block = x.max_ref_script_size_per_block().proposed();
    update.max_ref_script_size_per_tx = x.max_ref_script_size_per_tx().proposed();
    update.ref_script_cost_stride = x.ref_script_cost_stride().proposed();
    update.ref_script_cost_multiplier = x
        .ref_script_cost_multiplier()
        .proposed()
        .map(rational_number_to_u5c);
    update.max_pledge_leverage = match x.max_pledge_leverage().proposed() {
        Some(Nullable::Some(r)) => Some(Update::Leverage(rational_number_to_u5c(r))),
        Some(Nullable::Null) => Some(Update::NoLimit(true)),
        Some(Nullable::Undefined) | None => None,
    }
    .map(|x| u5c::MaxPledgeLeverageUpdate { update: Some(x) });
    update.min_pool_margin = x.min_pool_margin().proposed().map(rational_number_to_u5c);
    update.leios_announcement_period_length = x.leios_announcement_period_length().proposed();
    update.leios_vote_period_length = x.leios_vote_period_length().proposed();
    update.leios_diffusion_period_length = x.leios_diffusion_period_length().proposed();
    update.leios_committee_size = x.leios_committee_size().proposed().map(|x| x as u32);
    update.leios_quorum_stake_threshold = x
        .leios_quorum_stake_threshold()
        .proposed()
        .map(rational_number_to_u5c);
    update.max_endorser_block_references_size = x.max_endorser_block_references_size().proposed();
    update.max_endorser_block_txs_size = x.max_endorser_block_txs_size().proposed();
    update.max_endorser_block_execution_units = x
        .max_endorser_block_execution_units()
        .proposed()
        .map(execution_units_to_u5c);
    update.max_ref_script_size_per_endorser_block =
        x.max_ref_script_size_per_endorser_block().proposed();
    update.peras_min_candidate_block_age = x.peras_min_candidate_block_age().proposed();
    update.peras_healing_factor = x
        .peras_healing_factor()
        .proposed()
        .map(rational_number_to_u5c);
    update.peras_cert_boost = x.peras_cert_boost().proposed().map(|x| x as u32);
    update.peras_target_committee_size =
        x.peras_target_committee_size().proposed().map(|x| x as u32);
    update.peras_bootstrap_round = match x.peras_bootstrap_round().proposed() {
        Some(Nullable::Some(round)) => Some(PerasBootstrapRound::Round(round)),
        Some(Nullable::Null) => Some(PerasBootstrapRound::Unset(true)),
        Some(Nullable::Undefined) | None => None,
    }
    .map(|x| u5c::PerasBootstrapRoundUpdate { update: Some(x) });
    update.peras_quorum_threshold_safety_margin = x
        .peras_quorum_threshold_safety_margin()
        .proposed()
        .map(rational_number_to_u5c);
    update.ref_inputs_cost_per_multi_asset_policy = x
        .ref_inputs_cost_per_multi_asset_byte()
        .proposed()
        .and_then(u64_to_bigint);
    update.ref_inputs_cost_per_datum_byte = x
        .ref_inputs_cost_per_datum_byte()
        .proposed()
        .and_then(u64_to_bigint);

    update
}

/// The fields of a parameter set for the parameters after the DRep inactivity period.
fn dijkstra_pparams(params: &pallas_validate::utils::DijkstraProtParams) -> u5c::PParams {
    let r = |x: &pallas_primitives::RationalNumber| Some(rational_number_to_u5c(x.clone()));

    u5c::PParams {
        max_ref_script_size_per_block: Some(params.max_ref_script_size_per_block.into()),
        max_ref_script_size_per_tx: Some(params.max_ref_script_size_per_tx.into()),
        ref_script_cost_stride: Some(params.ref_script_cost_stride.into()),
        ref_script_cost_multiplier: r(&params.ref_script_cost_multiplier),
        max_pledge_leverage: params.max_pledge_leverage.as_ref().and_then(r),
        min_pool_margin: r(&params.min_pool_margin),
        leios_announcement_period_length: Some(params.leios_announcement_period_length.into()),
        leios_vote_period_length: Some(params.leios_vote_period_length.into()),
        leios_diffusion_period_length: Some(params.leios_diffusion_period_length.into()),
        leios_committee_size: Some(params.leios_committee_size.into()),
        leios_quorum_stake_threshold: r(&params.leios_quorum_stake_threshold),
        max_endorser_block_references_size: Some(params.max_endorser_block_references_size.into()),
        max_endorser_block_txs_size: Some(params.max_endorser_block_txs_size.into()),
        max_endorser_block_execution_units: Some(execution_units_to_u5c(
            params.max_endorser_block_ex_units,
        )),
        max_ref_script_size_per_endorser_block: Some(
            params.max_ref_script_size_per_endorser_block.into(),
        ),
        peras_min_candidate_block_age: Some(params.peras_min_candidate_block_age.into()),
        peras_healing_factor: r(&params.peras_healing_factor),
        peras_cert_boost: Some(params.peras_cert_boost.into()),
        peras_target_committee_size: Some(params.peras_target_committee_size.into()),
        peras_bootstrap_round: params.peras_bootstrap_round.map(u64::from),
        peras_quorum_threshold_safety_margin: r(&params.peras_quorum_threshold_safety_margin),
        ref_inputs_cost_per_multi_asset_policy: u64_to_bigint(
            params.ref_inputs_cost_per_multi_asset_byte,
        ),
        ref_inputs_cost_per_datum_byte: u64_to_bigint(params.ref_inputs_cost_per_datum_byte),
        ..Default::default()
    }
}

/// The deposit of one coin into one reward account.
fn map_direct_deposit(
    (account, coin): (&pallas_primitives::RewardAccount, &pallas_primitives::Coin),
) -> u5c::DirectDeposit {
    u5c::DirectDeposit {
        reward_account: account.to_vec().into(),
        coin: u64_to_bigint(*coin),
    }
}

/// The interval one reward account balance must fall within.
fn map_account_balance_interval(
    (account, interval): (
        &pallas_primitives::RewardAccount,
        &pallas_primitives::dijkstra::AccountBalanceInterval,
    ),
) -> u5c::AccountBalanceInterval {
    use pallas_primitives::dijkstra::AccountBalanceInterval;
    use u5c::account_balance_interval::Interval;

    let range = |lower: Option<u64>, upper: Option<u64>| {
        Some(Interval::Range(u5c::AccountBalanceRange {
            inclusive_lower_bound: lower.and_then(u64_to_bigint),
            exclusive_upper_bound: upper.and_then(u64_to_bigint),
        }))
    };

    u5c::AccountBalanceInterval {
        reward_account: account.to_vec().into(),
        interval: match *interval {
            AccountBalanceInterval::LowerBound(l) => range(Some(l), None),
            AccountBalanceInterval::Bounded(l, u) => range(Some(l), Some(u)),
            AccountBalanceInterval::UpperBound(u) => range(None, Some(u)),
            AccountBalanceInterval::Exact(c) => u64_to_bigint(c).map(Interval::Exact),
        },
    }
}

/// A key hash as a key credential.
fn map_key_hash(x: &pallas_primitives::AddrKeyhash) -> u5c::StakeCredential {
    map_credential(&pallas_primitives::StakeCredential::AddrKeyhash(*x))
}

/// The credentials at body key 14, key hashes before Dijkstra and guards from it on.
fn map_signers(x: &trv::MultiEraSigners) -> Vec<u5c::StakeCredential> {
    if let Some(x) = x.as_alonzo() {
        return x.iter().map(map_key_hash).collect();
    }

    if let Some(x) = x.as_dijkstra() {
        return map_guards(x);
    }

    vec![]
}

/// The credentials that guard a transaction, a bare key hash as a key credential.
fn map_guards(x: &pallas_primitives::dijkstra::Guards) -> Vec<u5c::StakeCredential> {
    use pallas_primitives::dijkstra::Guards;

    match x {
        Guards::AddrKeyhashes(x) => x.iter().map(map_key_hash).collect(),
        Guards::Credentials(x) => x.iter().map(map_credential).collect(),
    }
}

/// Sets the Leios and Peras fields of a mapped block from the block's header and body.
fn with_dijkstra_block_fields(mut mapped: u5c::Block, block: &trv::MultiEraBlock) -> u5c::Block {
    let header = block.header();

    if let Some(mapped) = mapped.header.as_mut() {
        mapped.body_contains_leios_certificate =
            header.block_body_contains_leios_cert().unwrap_or_default();
        mapped.endorser_block_announcement =
            header
                .eb_references_announcement()
                .map(|x| u5c::EndorserBlockAnnouncement {
                    references_hash: x.eb_hash.to_vec().into(),
                    references_size: x.eb_size,
                });
    }

    if let Some(mapped) = mapped.body.as_mut() {
        mapped.leios_certificate = block.leios_certificate().map(|x| u5c::LeiosCertificate {
            signers: x.signers.to_vec().into(),
            signature: x.signature.to_vec().into(),
        });
        mapped.peras_certificate = block
            .peras_certificate()
            .map(|x| x.to_vec().into())
            .unwrap_or_default();
    }

    mapped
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
            sub_transactions: tx
                .sub_transactions()
                .iter()
                .map(|x| self.map_tx_common(x, &self.resolve(x)))
                .collect(),
            starting_account_balance_intervals: tx
                .starting_account_balance_intervals()
                .into_iter()
                .flatten()
                .map(map_account_balance_interval)
                .collect(),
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
            direct_deposits: tx
                .direct_deposits()
                .into_iter()
                .flatten()
                .map(map_direct_deposit)
                .collect(),
            account_balance_intervals: tx
                .account_balance_intervals()
                .into_iter()
                .flatten()
                .map(map_account_balance_interval)
                .collect(),
            required_top_level_guards: tx
                .required_top_level_guards()
                .into_iter()
                .flatten()
                .map(|x| self.map_required_top_level_guard(x))
                .collect(),
        }
    }

    /// One credential required of the top level transaction, with no datum for a nil one.
    fn map_required_top_level_guard(
        &self,
        (credential, datum): (
            &pallas_primitives::StakeCredential,
            &pallas_primitives::Nullable<pallas_primitives::PlutusData>,
        ),
    ) -> u5c::RequiredTopLevelGuard {
        use pallas_primitives::Nullable;

        u5c::RequiredTopLevelGuard {
            credential: Some(map_credential(credential)),
            datum: match datum {
                Nullable::Some(x) => Some(self.map_plutus_datum(x)),
                Nullable::Null | Nullable::Undefined => None,
            },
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
        let cases = [
            (
                include_str!("../../../test_data/u5c1.block"),
                include_str!("../../../test_data/u5c_v1.json"),
                "u5c_v1.json",
            ),
            (
                include_str!("../../../test_data/dijkstra6.block"),
                include_str!("../../../test_data/u5c_v1_dijkstra.json"),
                "u5c_v1_dijkstra.json",
            ),
        ];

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

    /// The parameter update of the one proposal in a Dijkstra transaction fixture, mapped.
    fn proposed_update(name: &str) -> Option<u5c::PParamsUpdate> {
        let proposals = gov_tests::mapped_proposals(name);
        assert_eq!(proposals.len(), 1, "the fixture carries one proposal");

        match proposals[0]
            .gov_action
            .clone()
            .and_then(|x| x.governance_action)
        {
            Some(u5c::governance_action::GovernanceAction::ParameterChangeAction(x)) => {
                x.protocol_param_update
            }
            other => panic!("the proposal maps to a parameter change, not {other:?}"),
        }
    }

    #[test]
    fn a_dijkstra_parameter_change_maps_the_endorser_block_sizes_it_sets() {
        assert_eq!(
            proposed_update("dijkstra-param-change.tx"),
            Some(u5c::PParamsUpdate {
                max_endorser_block_references_size: Some(308_000),
                max_endorser_block_txs_size: Some(2_000_000),
                ..Default::default()
            }),
            "keys 45 and 46 map to their fields and every other field is absent"
        );
    }

    #[test]
    fn a_dijkstra_parameter_change_maps_the_endorser_block_reference_script_cap() {
        assert_eq!(
            proposed_update("dijkstra-proposal.tx"),
            Some(u5c::PParamsUpdate {
                max_ref_script_size_per_endorser_block: Some(20_000),
                ..Default::default()
            }),
            "key 48 maps to its field and every other field is absent"
        );
    }

    /// The key 38 member a Dijkstra update maps to, for the update CBOR given and an optional override of key 38.
    fn mapped_leverage(
        cbor: &[u8],
        key_38: Option<Option<pallas_codec::utils::Nullable<pallas_primitives::RationalNumber>>>,
    ) -> Option<u5c::max_pledge_leverage_update::Update> {
        let mut update: pallas_primitives::dijkstra::ProtocolParamUpdate =
            pallas_codec::minicbor::decode(cbor).expect("a parameter update map decodes");
        if let Some(value) = key_38 {
            update.max_pledge_leverage = value;
        }

        let update = trv::MultiEraParamUpdate::Dijkstra(Box::new(std::borrow::Cow::Owned(update)));
        Mapper::new(NoLedger)
            .map_pparams_update(&update)
            .max_pledge_leverage
            .and_then(|x| x.update)
    }

    #[test]
    fn a_dijkstra_update_maps_key_38_to_a_leverage_or_to_no_limit() {
        use pallas_codec::utils::Nullable;
        use u5c::max_pledge_leverage_update::Update;

        // {38: 1/2}
        assert_eq!(
            mapped_leverage(&[0xa1, 0x18, 0x26, 0xd8, 0x1e, 0x82, 0x01, 0x02], None),
            Some(Update::Leverage(u5c::RationalNumber {
                numerator: 1,
                denominator: 2,
            }))
        );
        assert_eq!(
            mapped_leverage(&[0xa0], Some(Some(Nullable::Null))),
            Some(Update::NoLimit(true)),
            "a proposed nil lifts the cap"
        );
    }

    #[test]
    fn an_update_without_key_38_maps_no_leverage() {
        assert_eq!(mapped_leverage(&[0xa0], None), None);

        // {3: 0}
        let update = conway_update(&[0xa1, 0x03, 0x00]);
        let update = trv::MultiEraParamUpdate::Conway(Box::new(std::borrow::Cow::Owned(update)));
        assert_eq!(
            Mapper::new(NoLedger).map_pparams_update(&update),
            u5c::PParamsUpdate {
                max_tx_size: Some(0),
                ..Default::default()
            },
            "a Conway update maps no field for a key after 33"
        );
    }

    /// A Dijkstra update decoded from its CBOR and mapped.
    fn mapped_dijkstra_update(cbor: &[u8]) -> u5c::PParamsUpdate {
        let update: pallas_primitives::dijkstra::ProtocolParamUpdate =
            pallas_codec::minicbor::decode(cbor).expect("a parameter update map decodes");
        let update = trv::MultiEraParamUpdate::Dijkstra(Box::new(std::borrow::Cow::Owned(update)));
        Mapper::new(NoLedger).map_pparams_update(&update)
    }

    #[test]
    fn a_dijkstra_update_maps_keys_34_to_37_and_39_to_44_and_47() {
        let r = |numerator, denominator| {
            Some(u5c::RationalNumber {
                numerator,
                denominator,
            })
        };
        // {34: 101, 35: 102, 36: 103, 37: 7/3, 39: 1/5, 40: 104, 41: 105, 42: 106, 43: 107, 44: 3/4, 47: [108, 109]}
        let cbor = hex::decode(
            "ab1822186518231866182418671825d81e8207031827d81e8201051828186818291869\
             182a186a182b186b182cd81e820304182f82186c186d",
        )
        .unwrap();

        assert_eq!(
            mapped_dijkstra_update(&cbor),
            u5c::PParamsUpdate {
                max_ref_script_size_per_block: Some(101),
                max_ref_script_size_per_tx: Some(102),
                ref_script_cost_stride: Some(103),
                ref_script_cost_multiplier: r(7, 3),
                min_pool_margin: r(1, 5),
                leios_announcement_period_length: Some(104),
                leios_vote_period_length: Some(105),
                leios_diffusion_period_length: Some(106),
                leios_committee_size: Some(107),
                leios_quorum_stake_threshold: r(3, 4),
                max_endorser_block_execution_units: Some(u5c::ExUnits {
                    memory: 108,
                    steps: 109,
                }),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_dijkstra_update_maps_keys_49_to_56() {
        use u5c::peras_bootstrap_round_update::Update;

        // {49: 113, 50: 7/3, 51: 114, 52: 115, 53: 116, 54: 1/9, 55: 117, 56: 118}
        let cbor = hex::decode(
            "a8183118711832d81e8207031833187218341873183518741836d81e8201091837187518381876",
        )
        .unwrap();

        assert_eq!(
            mapped_dijkstra_update(&cbor),
            u5c::PParamsUpdate {
                peras_min_candidate_block_age: Some(113),
                peras_healing_factor: Some(u5c::RationalNumber {
                    numerator: 7,
                    denominator: 3,
                }),
                peras_cert_boost: Some(114),
                peras_target_committee_size: Some(115),
                peras_bootstrap_round: Some(u5c::PerasBootstrapRoundUpdate {
                    update: Some(Update::Round(116)),
                }),
                peras_quorum_threshold_safety_margin: Some(u5c::RationalNumber {
                    numerator: 1,
                    denominator: 9,
                }),
                ref_inputs_cost_per_multi_asset_policy: u64_to_bigint(117),
                ref_inputs_cost_per_datum_byte: u64_to_bigint(118),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_dijkstra_update_maps_a_nil_at_key_38_or_53_to_its_unset_member() {
        // {38: nil, 53: nil}
        let mapped = mapped_dijkstra_update(&[0xa2, 0x18, 0x26, 0xf6, 0x18, 0x35, 0xf6]);

        assert_eq!(
            (mapped.max_pledge_leverage, mapped.peras_bootstrap_round),
            (
                Some(u5c::MaxPledgeLeverageUpdate {
                    update: Some(u5c::max_pledge_leverage_update::Update::NoLimit(true)),
                }),
                Some(u5c::PerasBootstrapRoundUpdate {
                    update: Some(u5c::peras_bootstrap_round_update::Update::Unset(true)),
                }),
            )
        );
        assert_eq!(
            mapped_dijkstra_update(&[0xa0]).peras_bootstrap_round,
            None,
            "an update without key 53 maps no bootstrap round"
        );
    }

    #[test]
    fn a_dijkstra_update_maps_an_undefined_at_key_38_or_53_to_no_member() {
        // {38: undefined, 53: undefined}
        let mapped = mapped_dijkstra_update(&[0xa2, 0x18, 0x26, 0xf7, 0x18, 0x35, 0xf7]);

        assert_eq!(
            (mapped.max_pledge_leverage, mapped.peras_bootstrap_round),
            (None, None)
        );
    }

    #[test]
    fn a_dijkstra_parameter_set_maps_the_fields_from_32_to_54() {
        let r = |numerator, denominator| {
            Some(u5c::RationalNumber {
                numerator,
                denominator,
            })
        };
        let mapped = Mapper::new(NoLedger).map_pparams(
            pallas_validate::utils::MultiEraProtocolParameters::Dijkstra(
                pparams_tests::dijkstra_param_set(),
            ),
        );

        assert_eq!(
            u5c::PParams {
                max_ref_script_size_per_block: Some(1_048_576),
                max_ref_script_size_per_tx: Some(204_800),
                ref_script_cost_stride: Some(25_600),
                ref_script_cost_multiplier: r(6, 5),
                max_pledge_leverage: r(10, 1),
                min_pool_margin: r(3, 200),
                leios_announcement_period_length: Some(1_000),
                leios_vote_period_length: Some(4_000),
                leios_diffusion_period_length: Some(7_000),
                leios_committee_size: Some(900),
                leios_quorum_stake_threshold: r(3, 4),
                max_endorser_block_references_size: Some(100_000),
                max_endorser_block_txs_size: Some(1_000_000),
                max_endorser_block_execution_units: Some(u5c::ExUnits {
                    memory: 310_000_000,
                    steps: 100_000_000_000,
                }),
                max_ref_script_size_per_endorser_block: Some(4_000_000),
                peras_min_candidate_block_age: Some(30),
                peras_healing_factor: r(3, 2),
                peras_cert_boost: Some(5),
                peras_target_committee_size: Some(400),
                peras_bootstrap_round: Some(9),
                peras_quorum_threshold_safety_margin: r(1, 10),
                ref_inputs_cost_per_multi_asset_policy: u64_to_bigint(1_001),
                ref_inputs_cost_per_datum_byte: u64_to_bigint(15),
                ..mapped.clone()
            },
            mapped,
            "each parameter after the DRep inactivity period maps to its field"
        );
    }

    #[test]
    fn a_dijkstra_parameter_set_without_a_leverage_cap_or_bootstrap_round_maps_neither() {
        let mut params = pparams_tests::dijkstra_param_set();
        params.max_pledge_leverage = None;
        params.peras_bootstrap_round = None;

        let mapped = Mapper::new(NoLedger)
            .map_pparams(pallas_validate::utils::MultiEraProtocolParameters::Dijkstra(params));

        assert_eq!(
            (mapped.max_pledge_leverage, mapped.peras_bootstrap_round),
            (None, None)
        );
    }

    #[test]
    fn a_block_before_dijkstra_maps_no_leios_or_peras_field() {
        let cbor = hex::decode(include_str!("../../../test_data/conway1.block")).unwrap();
        let block = trv::MultiEraBlock::decode(&cbor).unwrap();
        let mapped = Mapper::new(NoLedger).map_block(&block);

        let header = mapped.header.unwrap();
        let body = mapped.body.unwrap();
        assert_eq!(
            (
                header.body_contains_leios_certificate,
                header.endorser_block_announcement,
                body.leios_certificate,
                body.peras_certificate.to_vec(),
            ),
            (false, None, None, vec![])
        );
    }

    #[test]
    fn a_dijkstra_block_without_certificates_maps_no_leios_or_peras_field() {
        let block = dijkstra_block(include_str!("../../../test_data/dijkstra11.block"));
        let mapped = Mapper::new(NoLedger).map_block(&block);

        let header = mapped.header.unwrap();
        let body = mapped.body.unwrap();
        assert_eq!(
            (
                header.body_contains_leios_certificate,
                header.endorser_block_announcement,
                body.leios_certificate,
                body.peras_certificate.to_vec(),
            ),
            (false, None, None, vec![])
        );
    }

    #[test]
    fn a_dijkstra_block_maps_its_leios_certificate_and_announcement() {
        let block = dijkstra_block(include_str!("../../../test_data/dijkstra8.block"));
        let mapped = Mapper::new(NoLedger).map_block(&block);

        let header = mapped.header.unwrap();
        assert!(header.body_contains_leios_certificate);
        assert_eq!(
            header.endorser_block_announcement,
            Some(u5c::EndorserBlockAnnouncement {
                references_hash: hex::decode(
                    "de5f4b812d0e6dc3129510c6663de4ea99bbd6bf019ec2d541853242926fd446"
                )
                .unwrap()
                .into(),
                references_size: 39_495,
            })
        );

        let body = mapped.body.unwrap();
        let certificate = body
            .leios_certificate
            .expect("dijkstra8 carries a Leios certificate");
        assert_eq!(hex::encode(&certificate.signers), "f218a17300000e08200200");
        assert_eq!(
            hex::encode(&certificate.signature),
            "b033236ab20c0f6aeec3a32c78500aa532c23c442f914e4688e831a7972524955e2ceaa29a898ec813f7993d08bd6d18"
        );
        assert_eq!(body.peras_certificate.to_vec(), Vec::<u8>::new());
    }

    #[test]
    fn a_dijkstra_block_certifying_without_announcing_maps_no_announcement() {
        let block = dijkstra_block(include_str!("../../../test_data/dijkstra9.block"));
        let mapped = Mapper::new(NoLedger).map_block(&block);

        let header = mapped.header.unwrap();
        assert!(header.body_contains_leios_certificate);
        assert_eq!(header.endorser_block_announcement, None);
        assert!(mapped.body.unwrap().leios_certificate.is_some());
    }

    #[test]
    fn a_dijkstra_block_maps_its_peras_certificate_bytes() {
        use pallas_codec::minicbor;
        use pallas_primitives::dijkstra;

        let cbor = hex::decode(include_str!("../../../test_data/dijkstra3.block")).unwrap();
        let (_, mut block): (u16, dijkstra::Block) = minicbor::decode(&cbor).unwrap();
        block.block_body.peras_certificate =
            pallas_primitives::Nullable::Some(vec![0x22; 16].into());
        let cbor = minicbor::to_vec((8u16, &block)).unwrap();

        let block = trv::MultiEraBlock::decode(&cbor).unwrap();
        let mapped = Mapper::new(NoLedger).map_block(&block);

        assert_eq!(
            mapped.body.unwrap().peras_certificate.to_vec(),
            vec![0x22; 16]
        );
    }

    /// Reads the transaction id and output index of each input given.
    fn input_refs(inputs: &[u5c::TxInput]) -> Vec<(String, u32)> {
        inputs
            .iter()
            .map(|x| (hex::encode(&x.tx_hash), x.output_index))
            .collect()
    }

    #[test]
    fn a_transaction_without_sub_transactions_maps_none() {
        let conway =
            Mapper::new(NoLedger).map_tx(&conway_tx(include_str!("../../../test_data/conway9.tx")));
        let block = dijkstra_block(include_str!("../../../test_data/dijkstra3.block"));
        let dijkstra = Mapper::new(NoLedger).map_tx(&block.txs()[0]);

        assert_eq!(
            (
                conway.sub_transactions.len(),
                dijkstra.sub_transactions.len(),
                common(&dijkstra).direct_deposits.len(),
                common(&dijkstra).account_balance_intervals.len(),
                dijkstra.starting_account_balance_intervals.len(),
            ),
            (0, 0, 0, 0, 0),
            "a Conway transaction and a Dijkstra one whose body has none of keys 23, 25, 26 or 27 map to empty lists"
        );
    }

    #[test]
    fn a_dijkstra_transaction_maps_its_own_body_and_its_sub_transaction() {
        let tx = dijkstra_tx(include_str!("../../../test_data/dijkstra-subtx.tx"));
        let mapped = Mapper::new(NoLedger).map_tx(&tx);
        let outer = common(&mapped);

        assert_eq!(
            hex::encode(&outer.hash),
            "74e2116ca6e0c809f156aa062a9d4ee8b156322618846f1bdea5d9ad7a206a12",
            "the common fields hold the id of the transaction itself"
        );
        assert_eq!(
            (
                input_refs(&outer.inputs),
                outer
                    .outputs
                    .iter()
                    .map(|x| x.coin.clone())
                    .collect::<Vec<_>>(),
                input_refs(&outer.reference_inputs),
            ),
            (
                vec![(
                    "737549420add1f19d144809aa02e2ae68a89b1761368e3294fbb30ee1467e3e4".to_string(),
                    12
                )],
                vec![u64_to_bigint(1_903_631)],
                vec![
                    (
                        "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171"
                            .to_string(),
                        0
                    ),
                    (
                        "c095234678d98a74cd1488bda1971fbd2e9c828acf57f7673c679ec601abf7a6"
                            .to_string(),
                        0
                    ),
                ],
            ),
            "the outer body's one input, one output and two reference inputs map to the common fields"
        );

        assert_eq!(
            mapped.sub_transactions.len(),
            1,
            "the body has one sub transaction"
        );
        let sub = &mapped.sub_transactions[0];

        assert_eq!(
            hex::encode(&sub.hash),
            "63ac433eefaed71cf0fa2c7134f82ea38f3c6c338b3d5129c686c47b44162691",
            "the sub transaction's id is the hash of its own body"
        );
        assert_eq!(
            (
                input_refs(&sub.inputs),
                sub.outputs
                    .iter()
                    .map(|x| x.coin.clone())
                    .collect::<Vec<_>>(),
                input_refs(&sub.reference_inputs),
            ),
            (
                vec![(
                    "2ed1285cced47acb5f08502843d980d7231665af9d90ef33fe6751e0f9e0b171".to_string(),
                    0
                )],
                vec![u64_to_bigint(3_000_000)],
                vec![(
                    "c095234678d98a74cd1488bda1971fbd2e9c828acf57f7673c679ec601abf7a6".to_string(),
                    0
                )],
            ),
            "the sub body's one input, one output and one reference input map to the sub transaction"
        );
        assert_eq!(
            (hex::encode(&sub.script_data_hash), sub.guards.clone()),
            (
                "860576d43755cdb611c2f5fdd10d38a91e11362cebe52b198e8beacd900d883e".to_string(),
                vec![u5c::StakeCredential {
                    stake_credential: Some(u5c::stake_credential::StakeCredential::AddrKeyHash(
                        hex::decode("81aa16380175bef2da792c64e694d92e76f0b6c56b333499ea2662df")
                            .unwrap()
                            .into()
                    )),
                }],
            ),
            "the sub body's script data hash and bare key hash guard map to the sub transaction"
        );
    }

    #[test]
    fn reference_inputs_map_the_outputs_the_ledger_resolves_for_them() {
        let tx = dijkstra_tx(include_str!("../../../test_data/dijkstra-subtx.tx"));
        let reference_inputs = tx.reference_inputs();
        let ledger = HeldOutputs(crate::UtxoMap::from([
            (input_ref(&reference_inputs[0]), conway_output(2_000_000)),
            (input_ref(&reference_inputs[1]), conway_output(3_000_000)),
        ]));
        let mapped = Mapper::new(ledger).map_tx(&tx);

        assert_eq!(
            (
                resolved_coins(&common(&mapped).reference_inputs),
                resolved_coins(&mapped.sub_transactions[0].reference_inputs),
            ),
            (
                vec![u64_to_bigint(2_000_000), u64_to_bigint(3_000_000)],
                vec![u64_to_bigint(3_000_000)],
            ),
            "each reference input maps the output the ledger holds for it, the sub transaction's included"
        );
    }

    #[test]
    fn a_sub_transaction_input_the_ledger_does_not_hold_maps_no_output() {
        let tx = dijkstra_tx_with_guards();
        let ledger = HeldOutputs(crate::UtxoMap::from([(
            input_ref(&tx.inputs()[0]),
            conway_output(1_000_000),
        )]));
        let mapped = Mapper::new(ledger).map_tx(&tx);

        assert_eq!(
            (
                resolved_coins(&common(&mapped).inputs),
                resolved_coins(&mapped.sub_transactions[0].inputs),
            ),
            (vec![u64_to_bigint(1_000_000)], vec![None]),
            "the ledger holds the output of the outer input and not that of the sub transaction's input"
        );
    }

    #[test]
    fn a_sub_transaction_input_maps_the_output_the_ledger_resolves_for_it() {
        let tx = dijkstra_tx_with_guards();
        let ledger = HeldOutputs(crate::UtxoMap::from([
            (input_ref(&tx.inputs()[0]), conway_output(1_000_000)),
            (
                input_ref(&tx.sub_transactions()[0].inputs()[0]),
                conway_output(2_000_000),
            ),
        ]));
        let mapped = Mapper::new(ledger).map_tx(&tx);

        assert_eq!(
            (
                resolved_coins(&common(&mapped).inputs),
                resolved_coins(&mapped.sub_transactions[0].inputs),
            ),
            (
                vec![u64_to_bigint(1_000_000)],
                vec![u64_to_bigint(2_000_000)]
            ),
            "each input maps the output the ledger holds for it, the sub transaction's input included"
        );
    }

    /// The datum hash and the datum bytes mapped on a sub transaction's first output.
    fn sub_output_datum(cbor: &str) -> (Vec<u8>, Option<Vec<u8>>) {
        let tx = dijkstra_tx(cbor);
        let mapped = Mapper::new(NoLedger).map_tx(&tx);
        let datum = mapped.sub_transactions[0].outputs[0]
            .datum
            .clone()
            .expect("the output carries a datum");

        (datum.hash.to_vec(), datum.original_cbor.map(|x| x.to_vec()))
    }

    #[test]
    fn a_sub_transaction_mapped_alone_maps_the_datum_its_top_level_transaction_holds() {
        let cbor = include_str!("../../../test_data/dijkstra-sub-output-top-datum.tx").trim();
        let tx = dijkstra_tx(cbor);
        let sub = &tx.sub_transactions()[0];

        let mapped = Mapper::new(NoLedger).map_tx(sub);
        let datum = common(&mapped).outputs[0]
            .datum
            .clone()
            .expect("the output carries a datum");

        assert_eq!(
            datum.original_cbor.map(|x| x.to_vec()),
            Some(vec![0x18, 0x2b]),
            "a sub transaction maps the same datum alone as inside its top level transaction"
        );
    }

    #[test]
    fn a_sub_transaction_output_hash_maps_the_datum_its_top_level_transaction_holds() {
        let cbor = include_str!("../../../test_data/dijkstra-sub-output-top-datum.tx").trim();

        assert_eq!(
            sub_output_datum(cbor),
            (
                hex::decode("45262f40ee42b0f71855608c466ff80dec3728859a2de93ef71e56d9105510a6")
                    .unwrap(),
                Some(vec![0x18, 0x2b]),
            ),
            "the ledger accepts the datum for a sub transaction's output hash from the top level witnesses"
        );
    }

    #[test]
    fn a_sub_transaction_output_hash_the_batch_holds_no_datum_for_maps_the_hash_alone() {
        let cbor = include_str!("../../../test_data/dijkstra-sub-output-top-datum.tx")
            .trim()
            .replacen("04d9010281182b", "04d9010281182a", 1);

        assert_eq!(
            sub_output_datum(&cbor),
            (
                hex::decode("45262f40ee42b0f71855608c466ff80dec3728859a2de93ef71e56d9105510a6")
                    .unwrap(),
                None,
            ),
            "with the top level datum changed from 43 to 42, no datum in the batch hashes to the output's hash"
        );
    }

    #[test]
    fn a_dijkstra_transaction_maps_its_collateral_input_and_fee() {
        let tx = dijkstra_tx(include_str!("../../../test_data/dijkstra-subtx.tx"));
        let mapped = Mapper::new(NoLedger).map_tx(&tx);

        assert_eq!(
            (
                input_refs(&mapped.collateral.as_ref().unwrap().collateral),
                mapped.fee,
            ),
            (
                vec![(
                    "7727ec1dfb0f84f2ffeb51935f35850cf84cfabfca1957e8c74cf8fde871dd34".to_string(),
                    12
                )],
                u64_to_bigint(700_000)
            ),
            "the outer body's collateral input and fee map to the transaction"
        );
    }

    #[test]
    fn deposits_and_intervals_map_with_their_accounts() {
        use u5c::account_balance_interval::Interval;

        let mapped = Mapper::new(NoLedger).map_tx(&dijkstra_tx_with_account_fields());

        let range = |lower: Option<u64>, upper: Option<u64>| {
            Some(Interval::Range(u5c::AccountBalanceRange {
                inclusive_lower_bound: lower.and_then(u64_to_bigint),
                exclusive_upper_bound: upper.and_then(u64_to_bigint),
            }))
        };
        let interval =
            |account: [u8; 29], interval: Option<Interval>| u5c::AccountBalanceInterval {
                reward_account: account.to_vec().into(),
                interval,
            };

        let deposit = |account: [u8; 29], coin: u64| u5c::DirectDeposit {
            reward_account: account.to_vec().into(),
            coin: u64_to_bigint(coin),
        };

        assert_eq!(
            common(&mapped).direct_deposits,
            vec![
                deposit(DEPOSIT_ACCOUNT, DEPOSIT_COIN),
                deposit(SECOND_DEPOSIT_ACCOUNT, 15),
            ],
            "each of the body's deposits maps with its account and its coin, in body order"
        );

        assert_eq!(
            common(&mapped).account_balance_intervals,
            vec![
                interval(LOWER_BOUND_ACCOUNT, range(Some(5), None)),
                interval(UPPER_BOUND_ACCOUNT, range(None, Some(6))),
                interval(BOUNDED_ACCOUNT, range(Some(7), Some(8))),
                interval(COIN_ACCOUNT, u64_to_bigint(9).map(Interval::Exact)),
            ],
            "each interval keeps the bounds it was written with while a bare coin maps to an exact balance"
        );

        assert_eq!(
            mapped.starting_account_balance_intervals,
            vec![
                interval(STARTING_ACCOUNT, range(Some(10), None)),
                interval(SECOND_STARTING_ACCOUNT, range(None, Some(16))),
            ],
            "the starting intervals map to their own field, in body order"
        );

        assert_eq!(
            mapped
                .sub_transactions
                .iter()
                .map(|x| (
                    x.direct_deposits.clone(),
                    x.account_balance_intervals.clone()
                ))
                .collect::<Vec<_>>(),
            vec![
                (
                    vec![deposit(SUB_DEPOSIT_ACCOUNT, 12)],
                    vec![interval(SUB_INTERVAL_ACCOUNT, range(None, Some(13)))],
                ),
                (vec![deposit(SECOND_SUB_DEPOSIT_ACCOUNT, 14)], vec![]),
            ],
            "each sub body's deposit and interval map to its own sub transaction and not to the one holding it, in body order"
        );
    }

    #[test]
    fn a_body_without_guards_maps_none() {
        let mapped = Mapper::new(NoLedger).map_tx(&dijkstra_tx_with_account_fields());

        assert_eq!(
            (
                common(&mapped).guards.len(),
                mapped.sub_transactions[0].guards.len()
            ),
            (0, 0),
            "a Dijkstra body and a sub body without key 14 map to no guards"
        );
    }

    #[test]
    fn guards_map_with_their_key_or_script_tag() {
        use u5c::stake_credential::StakeCredential;

        let credential = |inner: StakeCredential| u5c::StakeCredential {
            stake_credential: Some(inner),
        };
        let mapped = Mapper::new(NoLedger).map_tx(&dijkstra_tx_with_guards());

        assert_eq!(
            common(&mapped).guards,
            vec![
                credential(StakeCredential::AddrKeyHash(GUARD_KEY_HASH.to_vec().into())),
                credential(StakeCredential::ScriptHash(
                    GUARD_SCRIPT_HASH.to_vec().into()
                )),
            ],
            "each credential of the body's guards maps with its key or script tag, in body order"
        );

        assert_eq!(
            mapped.sub_transactions[0].guards,
            vec![credential(StakeCredential::AddrKeyHash(
                SUB_GUARD_KEY_HASH.to_vec().into()
            ))],
            "a sub body's bare key hash maps to a key credential of the sub transaction"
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

    #[test]
    fn a_body_without_required_top_level_guards_maps_none() {
        let mapped = Mapper::new(NoLedger).map_tx(&dijkstra_tx_with_guards());

        assert_eq!(
            (
                common(&mapped).required_top_level_guards.len(),
                mapped.sub_transactions[0].required_top_level_guards.len()
            ),
            (0, 0),
            "a body and a sub body without key 24 map to no required top level guards"
        );
    }

    #[test]
    fn required_top_level_guards_map_with_their_credential_and_datum() {
        use u5c::stake_credential::StakeCredential;

        let guard = |inner: StakeCredential, datum: Option<u5c::plutus_data::PlutusData>| {
            u5c::RequiredTopLevelGuard {
                credential: Some(u5c::StakeCredential {
                    stake_credential: Some(inner),
                }),
                datum: datum.map(|x| u5c::PlutusData {
                    plutus_data: Some(x),
                }),
            }
        };
        let mapped = Mapper::new(NoLedger).map_tx(&dijkstra_tx_with_required_top_level_guards());

        assert_eq!(
            common(&mapped).required_top_level_guards,
            vec![
                guard(
                    StakeCredential::ScriptHash(TOP_LEVEL_GUARD_SCRIPT_HASH.to_vec().into()),
                    None,
                ),
                guard(
                    StakeCredential::AddrKeyHash(TOP_LEVEL_GUARD_KEY_HASH.to_vec().into()),
                    Some(u5c::plutus_data::PlutusData::BigInt(u5c::BigInt {
                        big_int: Some(u5c::big_int::BigInt::Int(TOP_LEVEL_GUARD_DATUM)),
                    })),
                ),
            ],
            "each entry of the body's key 24 maps with its credential, a nil datum as none, in the ledger's credential order with script credentials first"
        );

        assert_eq!(
            mapped.sub_transactions[0].required_top_level_guards,
            vec![guard(
                StakeCredential::AddrKeyHash(SUB_TOP_LEVEL_GUARD_KEY_HASH.to_vec().into()),
                Some(u5c::plutus_data::PlutusData::Constr(u5c::Constr {
                    tag: 121,
                    any_constructor: 0,
                    fields: vec![],
                })),
            )],
            "a sub body's key 24 maps to the sub transaction"
        );
    }

    #[test]
    fn a_required_top_level_guard_with_an_undefined_datum_maps_no_datum() {
        // [{0: [[0x15 * 32, 0]], 1: [], 2: 1000, 24: {[0, key hash]: undefined}}, {}, nil, true]
        let cbor = format!(
            "84a400d9010281825820{}000180021903e81818a18200581c{}f7a0f6f5",
            hex::encode([0x15; 32]),
            hex::encode(TOP_LEVEL_GUARD_KEY_HASH)
        );
        let tx = dijkstra_tx(&cbor);
        let mapped = Mapper::new(NoLedger).map_tx(&tx);

        assert_eq!(
            common(&mapped)
                .required_top_level_guards
                .iter()
                .map(|x| x.datum.clone())
                .collect::<Vec<_>>(),
            vec![None]
        );
    }

    #[test]
    fn a_guarding_redeemer_maps_to_the_guarding_purpose() {
        assert_eq!(
            Mapper::new(NoLedger).map_multi_era_purpose(&trv::MultiEraRedeemerTag::Guarding),
            u5c::RedeemerPurpose::Guarding,
            "a guarding redeemer maps to the purpose of the same name"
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
    fn a_guard_clause_maps_to_the_credential_it_names() {
        use pallas_primitives::{StakeCredential, dijkstra};

        let script = dijkstra::NativeScript::ScriptAll(vec![
            dijkstra::NativeScript::ScriptRequireGuard(StakeCredential::ScriptHash(
                [0x7a; 28].into(),
            )),
            dijkstra::NativeScript::ScriptPubkey([0x44; 28].into()),
        ]);

        let mapped = Mapper::<NoLedger>::map_any_native_script(
            &trv::MultiEraNativeScript::from_decoded_dijkstra(&script),
        );

        let Some(u5c::native_script::NativeScript::ScriptAll(list)) = mapped.native_script else {
            panic!(
                "the root clause is script_all, got {:?}",
                mapped.native_script
            );
        };
        assert_eq!(
            list.items[0].native_script,
            Some(u5c::native_script::NativeScript::ScriptRequireGuard(
                u5c::StakeCredential {
                    stake_credential: Some(u5c::stake_credential::StakeCredential::ScriptHash(
                        [0x7a; 28].to_vec().into()
                    )),
                }
            )),
            "the guard maps to the credential it requires, of the kind it names"
        );
    }

    #[test]
    fn a_dijkstra_pool_registration_maps_the_bls_key_it_fills() {
        let block = dijkstra_block(include_str!("../../../test_data/dijkstra6.block"));
        let txs = block.txs();
        let expected: Vec<u5c::PoolBlsKey> = txs
            .iter()
            .flat_map(|tx| tx.certs())
            .filter_map(|cert| {
                cert.bls_key().map(|k| u5c::PoolBlsKey {
                    bls_pubkey: k.bls_pubkey.to_vec().into(),
                    bls_possession_proof: k.bls_possession_proof.to_vec().into(),
                })
            })
            .collect();
        assert_eq!(
            expected.len(),
            2,
            "this block's two pool registrations each fill the BLS key slot"
        );

        let mapped = Mapper::new(NoLedger).map_block(&block);
        let found: Vec<u5c::PoolBlsKey> = mapped
            .body
            .iter()
            .flat_map(|body| body.tx.iter())
            .flat_map(|tx| common(tx).certificates.iter())
            .filter_map(|cert| match &cert.certificate {
                Some(u5c::certificate::Certificate::PoolRegistration(x)) => x.bls_key.clone(),
                _ => None,
            })
            .collect();

        assert_eq!(
            found, expected,
            "each pool registration's key and proof map to its certificate"
        );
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
