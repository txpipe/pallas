use std::{collections::BTreeMap, ops::Deref};

use super::data::Data;
use super::script_context::{
    ScriptContext, ScriptInfo, ScriptPurpose, TimeRange, TxInInfo, TxInfo, from_alonzo_output,
};
use pallas_addresses::{
    Address, ShelleyDelegationPart, ShelleyPaymentPart, StakeAddress, StakePayload,
};
use pallas_codec::utils::{
    AnyUInt, Bytes, Int, KeepRaw, KeyValuePairs, NonEmptyKeyValuePairs, Nullable, PositiveCoin,
};
use pallas_crypto::hash::Hash;
use pallas_primitives::NonZeroInt;
use pallas_primitives::conway::{
    AssetName, BigInt, Certificate, Coin, Constitution, Constr, CostModels, DRep,
    DRepVotingThresholds, DatumOption, ExUnitPrices, ExUnits, GovAction, GovActionId, Mint,
    PlutusData, PolicyId, PoolVotingThresholds, ProposalProcedure, ProtocolParamUpdate,
    RationalNumber, Redeemer, ScriptRef, StakeCredential, TransactionInput, TransactionOutput,
    Value, Vote, Voter, VotingProcedure,
};
use pallas_traverse::{ComputeHash, MultiEraNativeScript};

pub fn convert_tag_to_constr(tag: u64) -> Option<u64> {
    if (121..=127).contains(&tag) {
        Some(tag - 121)
    } else if (1280..=1400).contains(&tag) {
        Some(tag - 1280 + 7)
    } else {
        None
    }
}

pub fn convert_constr_to_tag(constr: u64) -> Option<u64> {
    if (0..=6).contains(&constr) {
        Some(121 + constr)
    } else if (7..=127).contains(&constr) {
        Some(1280 - 7 + constr)
    } else {
        None // 102 otherwise
    }
}

pub static ANY_TAG: u64 = 102;

fn wrap_multiple_with_constr(index: u64, data: Vec<PlutusData>) -> PlutusData {
    let converted = convert_constr_to_tag(index);
    PlutusData::Constr(Constr {
        tag: converted.unwrap_or(ANY_TAG),
        any_constructor: converted.map_or(Some(index), |_| None),
        fields: pallas_codec::utils::MaybeIndefArray::Indef(data),
    })
}

fn wrap_with_constr(index: u64, data: PlutusData) -> PlutusData {
    wrap_multiple_with_constr(index, vec![data])
}

fn empty_constr(index: u64) -> PlutusData {
    wrap_multiple_with_constr(index, vec![])
}

struct WithWrappedTransactionId<'a, T>(&'a T);

struct WithWrappedStakeCredential<'a, T>(&'a T);

struct WithZeroAdaAsset<'a, T>(&'a T);

struct WithOptionDatum<'a, T>(&'a T);

struct WithArrayRational<'a, T>(&'a T);

struct WithPartialCertificates<'a, T>(&'a T);

struct WithNeverRegistrationDeposit<'a, T>(&'a T);

pub trait ToPlutusData {
    fn to_plutus_data(&self) -> PlutusData;
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct MintValue {
    pub mint_value: Mint,
}

impl ToPlutusData for bool {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            false => empty_constr(0),
            true => empty_constr(1),
        }
    }
}
impl ToPlutusData for StakeAddress {
    fn to_plutus_data(&self) -> PlutusData {
        match self.payload() {
            StakePayload::Stake(x) => wrap_with_constr(0, x.to_plutus_data()),
            StakePayload::Script(x) => wrap_with_constr(1, x.to_plutus_data()),
        }
    }
}

impl ToPlutusData for Address {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            Address::Shelley(shelley_address) => {
                let payment_part = shelley_address.payment();
                let stake_part = shelley_address.delegation();

                let payment_part_plutus_data = match payment_part {
                    ShelleyPaymentPart::Key(payment_keyhash) => {
                        wrap_with_constr(0, payment_keyhash.to_plutus_data())
                    }
                    ShelleyPaymentPart::Script(script_hash) => {
                        wrap_with_constr(1, script_hash.to_plutus_data())
                    }
                };

                let stake_part_plutus_data = match stake_part {
                    ShelleyDelegationPart::Key(stake_keyhash) => Some(wrap_with_constr(
                        0,
                        StakeCredential::AddrKeyhash(*stake_keyhash).to_plutus_data(),
                    ))
                    .to_plutus_data(),
                    ShelleyDelegationPart::Script(script_hash) => Some(wrap_with_constr(
                        0,
                        StakeCredential::ScriptHash(*script_hash).to_plutus_data(),
                    ))
                    .to_plutus_data(),
                    ShelleyDelegationPart::Pointer(pointer) => Some(wrap_multiple_with_constr(
                        1,
                        vec![
                            pointer.slot().to_plutus_data(),
                            pointer.tx_idx().to_plutus_data(),
                            pointer.cert_idx().to_plutus_data(),
                        ],
                    ))
                    .to_plutus_data(),
                    ShelleyDelegationPart::Null => None::<StakeCredential>.to_plutus_data(),
                };

                wrap_multiple_with_constr(0, vec![payment_part_plutus_data, stake_part_plutus_data])
            }
            Address::Stake(stake_address) => stake_address.to_plutus_data(),
            _ => unreachable!(),
        }
    }
}

impl ToPlutusData for WithWrappedTransactionId<'_, TransactionInput> {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                wrap_with_constr(0, self.0.transaction_id.to_plutus_data()),
                PlutusData::BigInt(BigInt::Int((self.0.index as i128).try_into().unwrap())),
            ],
        )
    }
}

impl ToPlutusData for TransactionInput {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                self.transaction_id.to_plutus_data(),
                PlutusData::BigInt(BigInt::Int((self.index as i128).try_into().unwrap())),
            ],
        )
    }
}

impl<const BYTES: usize> ToPlutusData for Hash<BYTES> {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BoundedBytes(self.to_vec().into())
    }
}

impl ToPlutusData for Bytes {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BoundedBytes(self.to_vec().into())
    }
}

impl<K: ToPlutusData, V: ToPlutusData> ToPlutusData for (K, V) {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(0, vec![self.0.to_plutus_data(), self.1.to_plutus_data()])
    }
}

impl<A> ToPlutusData for Vec<A>
where
    A: ToPlutusData,
{
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::Array(pallas_codec::utils::MaybeIndefArray::Def(
            self.iter().map(|p| p.to_plutus_data()).collect(),
        ))
    }
}

impl<K, V> ToPlutusData for KeyValuePairs<K, V>
where
    K: ToPlutusData + Clone,
    V: ToPlutusData + Clone,
{
    fn to_plutus_data(&self) -> PlutusData {
        let mut data_vec: Vec<(PlutusData, PlutusData)> = vec![];
        for (key, value) in self.iter() {
            data_vec.push((key.to_plutus_data(), value.to_plutus_data()))
        }
        PlutusData::Map(KeyValuePairs::Def(data_vec))
    }
}

impl<K, V> ToPlutusData for BTreeMap<K, V>
where
    K: ToPlutusData + Clone,
    V: ToPlutusData + Clone,
{
    fn to_plutus_data(&self) -> PlutusData {
        let mut data_vec: Vec<(PlutusData, PlutusData)> = vec![];
        for (key, value) in self.iter() {
            data_vec.push((key.to_plutus_data(), value.to_plutus_data()))
        }
        PlutusData::Map(KeyValuePairs::Def(data_vec))
    }
}

impl ToPlutusData for WithWrappedTransactionId<'_, KeyValuePairs<ScriptPurpose, Redeemer>> {
    fn to_plutus_data(&self) -> PlutusData {
        let mut data_vec: Vec<(PlutusData, PlutusData)> = vec![];
        for (key, value) in self.0.iter() {
            data_vec.push((
                WithWrappedTransactionId(key).to_plutus_data(),
                value.to_plutus_data(),
            ))
        }
        PlutusData::Map(KeyValuePairs::Def(data_vec))
    }
}

impl ToPlutusData for WithNeverRegistrationDeposit<'_, Vec<Certificate>> {
    fn to_plutus_data(&self) -> PlutusData {
        self.0
            .iter()
            .map(WithNeverRegistrationDeposit)
            .collect::<Vec<_>>()
            .to_plutus_data()
    }
}

impl ToPlutusData for WithNeverRegistrationDeposit<'_, KeyValuePairs<ScriptPurpose, Redeemer>> {
    fn to_plutus_data(&self) -> PlutusData {
        let mut data_vec: Vec<(PlutusData, PlutusData)> = vec![];
        for (key, value) in self.0.iter() {
            data_vec.push((
                WithNeverRegistrationDeposit(key).to_plutus_data(),
                value.to_plutus_data(),
            ))
        }
        PlutusData::Map(KeyValuePairs::Def(data_vec))
    }
}

impl<T: ToPlutusData> ToPlutusData for KeepRaw<'_, T> {
    fn to_plutus_data(&self) -> PlutusData {
        self.deref().to_plutus_data()
    }
}

impl<A: ToPlutusData> ToPlutusData for Option<A> {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            None => empty_constr(1),
            Some(data) => wrap_with_constr(0, data.to_plutus_data()),
        }
    }
}

impl ToPlutusData for Option<KeepRaw<'_, DatumOption<'_>>> {
    // NoOutputDatum = 0 | OutputDatumHash = 1 | OutputDatum = 2
    fn to_plutus_data(&self) -> PlutusData {
        self.clone().map(|x| x.unwrap()).to_plutus_data()
    }
}

impl ToPlutusData for Option<DatumOption<'_>> {
    // NoOutputDatum = 0 | OutputDatumHash = 1 | OutputDatum = 2
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            None => empty_constr(0),
            Some(option) => match option {
                DatumOption::Hash(hash) => wrap_with_constr(1, hash.to_plutus_data()),
                DatumOption::Data(data) => wrap_with_constr(2, data.0.clone().unwrap()),
            },
        }
    }
}

impl ToPlutusData for AnyUInt {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            AnyUInt::U8(n) => PlutusData::BigInt(BigInt::Int(Int::from(*n as i64))),
            AnyUInt::U16(n) => PlutusData::BigInt(BigInt::Int(Int::from(*n as i64))),
            AnyUInt::U32(n) => PlutusData::BigInt(BigInt::Int(Int::from(*n as i64))),
            AnyUInt::U64(n) => PlutusData::BigInt(BigInt::Int(Int::try_from(*n as i128).unwrap())),
            AnyUInt::MajorByte(n) => PlutusData::BigInt(BigInt::Int(Int::from(*n as i64))), /* is this correct? I don't know exactly what is does */
        }
    }
}

impl ToPlutusData for Int {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(*self))
    }
}

impl ToPlutusData for BigInt {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(self.clone())
    }
}

impl ToPlutusData for i64 {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(Int::from(*self)))
    }
}

impl ToPlutusData for u32 {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(Int::try_from(*self as i128).unwrap()))
    }
}

impl ToPlutusData for u64 {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(Int::try_from(*self as i128).unwrap()))
    }
}

impl ToPlutusData for usize {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::BigInt(BigInt::Int(Int::try_from(*self as i128).unwrap()))
    }
}

impl ToPlutusData for PositiveCoin {
    fn to_plutus_data(&self) -> PlutusData {
        u64::from(self).to_plutus_data()
    }
}

fn normalize_multiassets(
    multiassets: &BTreeMap<PolicyId, BTreeMap<AssetName, PositiveCoin>>,
) -> Vec<(PolicyId, NonEmptyKeyValuePairs<AssetName, PositiveCoin>)> {
    multiassets
        .iter()
        .filter_map(|(policy_id, tokens)| {
            let non_zero: Vec<(AssetName, PositiveCoin)> = tokens
                .iter()
                .filter(|(_, amount)| u64::from(**amount) != 0)
                .map(|(asset_name, amount)| (asset_name.clone(), *amount))
                .collect();
            NonEmptyKeyValuePairs::try_from(non_zero)
                .ok()
                .map(|kvp| (*policy_id, kvp))
        })
        .collect()
}

impl ToPlutusData for WithZeroAdaAsset<'_, Value> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            Value::Coin(coin) => {
                PlutusData::Map(KeyValuePairs::Def(vec![coin_to_plutus_data(coin)]))
            }
            Value::Multiasset(coin, multiassets) => {
                let transformed = normalize_multiassets(multiassets);

                value_to_plutus_data(
                    transformed.iter(),
                    |amount| u64::from(amount).to_plutus_data(),
                    vec![coin_to_plutus_data(coin)],
                )
            }
        }
    }
}

impl ToPlutusData for Value {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            Value::Coin(coin) => PlutusData::Map(KeyValuePairs::Def(if *coin > 0 {
                vec![coin_to_plutus_data(coin)]
            } else {
                vec![]
            })),
            Value::Multiasset(coin, multiassets) => {
                let transformed = normalize_multiassets(multiassets);

                value_to_plutus_data(
                    transformed.iter(),
                    |amount| u64::from(amount).to_plutus_data(),
                    if *coin > 0 {
                        vec![coin_to_plutus_data(coin)]
                    } else {
                        vec![]
                    },
                )
            }
        }
    }
}

impl ToPlutusData for WithZeroAdaAsset<'_, MintValue> {
    fn to_plutus_data(&self) -> PlutusData {
        let transformed: Vec<(PolicyId, NonEmptyKeyValuePairs<AssetName, NonZeroInt>)> = self
            .0
            .mint_value
            .iter()
            .map(|(policy_id, tokens)| {
                let kvp = NonEmptyKeyValuePairs::try_from(
                    tokens
                        .iter()
                        .map(|(asset_name, amount)| (asset_name.clone(), *amount))
                        .collect::<Vec<_>>(),
                )
                .expect("Empty tokens map");
                (*policy_id, kvp)
            })
            .collect();

        value_to_plutus_data(
            transformed.iter(),
            |amount| i64::from(amount).to_plutus_data(),
            vec![(
                Bytes::from(vec![]).to_plutus_data(),
                PlutusData::Map(KeyValuePairs::Def(vec![(
                    AssetName::from(vec![]).to_plutus_data(),
                    0_i64.to_plutus_data(),
                )])),
            )],
        )
    }
}

impl ToPlutusData for MintValue {
    fn to_plutus_data(&self) -> PlutusData {
        let transformed: Vec<(PolicyId, NonEmptyKeyValuePairs<AssetName, NonZeroInt>)> = self
            .mint_value
            .iter()
            .map(|(policy_id, tokens)| {
                let kvp = NonEmptyKeyValuePairs::try_from(
                    tokens
                        .iter()
                        .map(|(asset_name, amount)| (asset_name.clone(), *amount))
                        .collect::<Vec<_>>(),
                )
                .expect("Empty tokens map");
                (*policy_id, kvp)
            })
            .collect();

        value_to_plutus_data(
            transformed.iter(),
            |amount| i64::from(amount).to_plutus_data(),
            vec![],
        )
    }
}

fn value_to_plutus_data<'a, I, Q>(
    mint: I,
    from_quantity: fn(&'a Q) -> PlutusData,
    mut data_vec: Vec<(PlutusData, PlutusData)>,
) -> PlutusData
where
    I: Iterator<Item = &'a (PolicyId, NonEmptyKeyValuePairs<AssetName, Q>)>,
    Q: Clone,
{
    for (policy_id, assets) in mint {
        let mut assets_vec = vec![];
        for (asset, amount) in assets.iter() {
            assets_vec.push((asset.to_plutus_data(), from_quantity(amount)));
        }
        data_vec.push((
            policy_id.to_plutus_data(),
            PlutusData::Map(KeyValuePairs::Def(assets_vec)),
        ));
    }

    PlutusData::Map(KeyValuePairs::Def(data_vec))
}

fn coin_to_plutus_data(coin: &Coin) -> (PlutusData, PlutusData) {
    (
        Bytes::from(vec![]).to_plutus_data(),
        PlutusData::Map(KeyValuePairs::Def(vec![(
            AssetName::from(vec![]).to_plutus_data(),
            coin.to_plutus_data(),
        )])),
    )
}

impl ToPlutusData for ScriptRef<'_> {
    fn to_plutus_data(&self) -> PlutusData {
        match &self {
            // The ledger hashes a native script's bytes as written, which a
            // re-encoding need not reproduce.
            ScriptRef::NativeScript(native_script) => {
                MultiEraNativeScript::from_alonzo_compatible(native_script)
                    .hash()
                    .to_plutus_data()
            }
            ScriptRef::PlutusV1Script(plutus_v1) => plutus_v1.compute_hash().to_plutus_data(),
            ScriptRef::PlutusV2Script(plutus_v2) => plutus_v2.compute_hash().to_plutus_data(),
            ScriptRef::PlutusV3Script(plutus_v3) => plutus_v3.compute_hash().to_plutus_data(),
        }
    }
}

impl<'a> ToPlutusData for WithOptionDatum<'a, WithZeroAdaAsset<'a, Vec<TransactionOutput<'_>>>> {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::Array(pallas_codec::utils::MaybeIndefArray::Def(
            self.0
                .0
                .iter()
                .map(|p| WithOptionDatum(&WithZeroAdaAsset(p)).to_plutus_data())
                .collect(),
        ))
    }
}

impl ToPlutusData for WithZeroAdaAsset<'_, Vec<TransactionOutput<'_>>> {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::Array(pallas_codec::utils::MaybeIndefArray::Def(
            self.0
                .iter()
                .map(|p| WithZeroAdaAsset(p).to_plutus_data())
                .collect(),
        ))
    }
}

impl<'a> ToPlutusData for WithOptionDatum<'a, WithZeroAdaAsset<'a, TransactionOutput<'_>>> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0.0 {
            TransactionOutput::Legacy(legacy_output) => {
                WithOptionDatum(&WithZeroAdaAsset(&from_alonzo_output(legacy_output)))
                    .to_plutus_data()
            }

            TransactionOutput::PostAlonzo(post_alonzo_output) => wrap_multiple_with_constr(
                0,
                vec![
                    Address::from_bytes(&post_alonzo_output.address)
                        .unwrap()
                        .to_plutus_data(),
                    WithZeroAdaAsset(&post_alonzo_output.value).to_plutus_data(),
                    match post_alonzo_output.datum_option.clone().map(|x| x.unwrap()) {
                        Some(DatumOption::Hash(hash)) => Some(hash).to_plutus_data(),
                        _ => None::<Hash<32>>.to_plutus_data(),
                    },
                ],
            ),
        }
    }
}

impl ToPlutusData for WithZeroAdaAsset<'_, TransactionOutput<'_>> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            TransactionOutput::Legacy(legacy_output) => {
                WithZeroAdaAsset(&from_alonzo_output(legacy_output)).to_plutus_data()
            }
            TransactionOutput::PostAlonzo(post_alonzo_output) => wrap_multiple_with_constr(
                0,
                vec![
                    Address::from_bytes(&post_alonzo_output.address)
                        .unwrap()
                        .to_plutus_data(),
                    WithZeroAdaAsset(&post_alonzo_output.value).to_plutus_data(),
                    post_alonzo_output
                        .datum_option
                        .clone()
                        .map(|x| x.unwrap())
                        .to_plutus_data(),
                    post_alonzo_output
                        .script_ref
                        .as_ref()
                        .map(|s| s.clone().unwrap())
                        .to_plutus_data(),
                ],
            ),
        }
    }
}

impl ToPlutusData for TransactionOutput<'_> {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            TransactionOutput::Legacy(legacy_output) => {
                from_alonzo_output(legacy_output).to_plutus_data()
            }
            TransactionOutput::PostAlonzo(post_alonzo_output) => wrap_multiple_with_constr(
                0,
                vec![
                    Address::from_bytes(&post_alonzo_output.address)
                        .unwrap()
                        .to_plutus_data(),
                    post_alonzo_output.value.to_plutus_data(),
                    post_alonzo_output.datum_option.to_plutus_data(),
                    post_alonzo_output
                        .script_ref
                        .as_ref()
                        .map(|s| s.clone().unwrap())
                        .to_plutus_data(),
                ],
            ),
        }
    }
}

impl ToPlutusData for StakeCredential {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            StakeCredential::AddrKeyhash(addr_keyhas) => {
                wrap_with_constr(0, addr_keyhas.to_plutus_data())
            }
            StakeCredential::ScriptHash(script_hash) => {
                wrap_with_constr(1, script_hash.to_plutus_data())
            }
        }
    }
}

impl ToPlutusData for WithPartialCertificates<'_, Vec<Certificate>> {
    fn to_plutus_data(&self) -> PlutusData {
        self.0
            .iter()
            .map(WithPartialCertificates)
            .collect::<Vec<_>>()
            .to_plutus_data()
    }
}

impl ToPlutusData for WithPartialCertificates<'_, Certificate> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            Certificate::StakeRegistration(stake_credential)
            | Certificate::Reg(stake_credential, _) => wrap_with_constr(
                0,
                WithWrappedStakeCredential(stake_credential).to_plutus_data(),
            ),

            Certificate::StakeDeregistration(stake_credential)
            | Certificate::UnReg(stake_credential, _) => wrap_with_constr(
                1,
                WithWrappedStakeCredential(stake_credential).to_plutus_data(),
            ),

            Certificate::StakeDelegation(stake_credential, pool_keyhash) => {
                wrap_multiple_with_constr(
                    2,
                    vec![
                        WithWrappedStakeCredential(stake_credential).to_plutus_data(),
                        pool_keyhash.to_plutus_data(),
                    ],
                )
            }

            Certificate::PoolRegistration {
                operator,
                vrf_keyhash,
                pledge: _,
                cost: _,
                margin: _,
                reward_account: _,
                pool_owners: _,
                relays: _,
                pool_metadata: _,
            } => wrap_multiple_with_constr(
                3,
                vec![operator.to_plutus_data(), vrf_keyhash.to_plutus_data()],
            ),

            Certificate::PoolRetirement(pool_keyhash, epoch) => wrap_multiple_with_constr(
                4,
                vec![pool_keyhash.to_plutus_data(), epoch.to_plutus_data()],
            ),

            certificate => {
                unreachable!("unexpected certificate type in V1/V2 script context: {certificate:?}")
            }
        }
    }
}

impl ToPlutusData for WithNeverRegistrationDeposit<'_, Certificate> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            Certificate::StakeRegistration(stake_credential) => wrap_multiple_with_constr(
                0,
                vec![
                    stake_credential.to_plutus_data(),
                    None::<PlutusData>.to_plutus_data(),
                ],
            ),

            Certificate::Reg(stake_credential, _) => wrap_multiple_with_constr(
                0,
                vec![
                    stake_credential.to_plutus_data(),
                    None::<PlutusData>.to_plutus_data(),
                ],
            ),

            Certificate::StakeDeregistration(stake_credential) => wrap_multiple_with_constr(
                1,
                vec![
                    stake_credential.to_plutus_data(),
                    None::<PlutusData>.to_plutus_data(),
                ],
            ),

            Certificate::UnReg(stake_credential, _) => wrap_multiple_with_constr(
                1,
                vec![
                    stake_credential.to_plutus_data(),
                    None::<PlutusData>.to_plutus_data(),
                ],
            ),

            Certificate::StakeDelegation(stake_credential, pool_id) => wrap_multiple_with_constr(
                2,
                vec![
                    stake_credential.to_plutus_data(),
                    wrap_with_constr(0, pool_id.to_plutus_data()),
                ],
            ),

            Certificate::VoteDeleg(stake_credential, drep) => wrap_multiple_with_constr(
                2,
                vec![
                    stake_credential.to_plutus_data(),
                    wrap_with_constr(1, drep.to_plutus_data()),
                ],
            ),

            Certificate::StakeVoteDeleg(stake_credential, pool_id, drep) => {
                wrap_multiple_with_constr(
                    2,
                    vec![
                        stake_credential.to_plutus_data(),
                        wrap_multiple_with_constr(
                            2,
                            vec![pool_id.to_plutus_data(), drep.to_plutus_data()],
                        ),
                    ],
                )
            }

            Certificate::StakeRegDeleg(stake_credential, pool_id, deposit) => {
                wrap_multiple_with_constr(
                    3,
                    vec![
                        stake_credential.to_plutus_data(),
                        wrap_multiple_with_constr(0, vec![pool_id.to_plutus_data()]),
                        deposit.to_plutus_data(),
                    ],
                )
            }

            Certificate::VoteRegDeleg(stake_credential, drep, deposit) => {
                wrap_multiple_with_constr(
                    3,
                    vec![
                        stake_credential.to_plutus_data(),
                        wrap_multiple_with_constr(1, vec![drep.to_plutus_data()]),
                        deposit.to_plutus_data(),
                    ],
                )
            }

            Certificate::StakeVoteRegDeleg(stake_credential, pool_id, drep, deposit) => {
                wrap_multiple_with_constr(
                    3,
                    vec![
                        stake_credential.to_plutus_data(),
                        wrap_multiple_with_constr(
                            2,
                            vec![pool_id.to_plutus_data(), drep.to_plutus_data()],
                        ),
                        deposit.to_plutus_data(),
                    ],
                )
            }

            Certificate::RegDRepCert(drep_credential, deposit, _anchor) => {
                wrap_multiple_with_constr(
                    4,
                    vec![drep_credential.to_plutus_data(), deposit.to_plutus_data()],
                )
            }

            Certificate::UpdateDRepCert(drep_credential, _anchor) => {
                wrap_multiple_with_constr(5, vec![drep_credential.to_plutus_data()])
            }

            Certificate::UnRegDRepCert(drep_credential, deposit) => wrap_multiple_with_constr(
                6,
                vec![drep_credential.to_plutus_data(), deposit.to_plutus_data()],
            ),

            Certificate::PoolRegistration {
                operator,
                vrf_keyhash,
                pledge: _,
                cost: _,
                margin: _,
                reward_account: _,
                pool_owners: _,
                relays: _,
                pool_metadata: _,
            } => wrap_multiple_with_constr(
                7,
                vec![operator.to_plutus_data(), vrf_keyhash.to_plutus_data()],
            ),

            Certificate::PoolRetirement(pool_keyhash, epoch) => wrap_multiple_with_constr(
                8,
                vec![pool_keyhash.to_plutus_data(), epoch.to_plutus_data()],
            ),

            Certificate::AuthCommitteeHot(cold_credential, hot_credential) => {
                wrap_multiple_with_constr(
                    9,
                    vec![
                        cold_credential.to_plutus_data(),
                        hot_credential.to_plutus_data(),
                    ],
                )
            }

            Certificate::ResignCommitteeCold(cold_credential, _anchor) => {
                wrap_multiple_with_constr(10, vec![cold_credential.to_plutus_data()])
            }
        }
    }
}

impl ToPlutusData for DRep {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            DRep::Key(hash) => {
                wrap_with_constr(0, StakeCredential::AddrKeyhash(*hash).to_plutus_data())
            }
            DRep::Script(hash) => {
                wrap_with_constr(0, StakeCredential::ScriptHash(*hash).to_plutus_data())
            }
            DRep::Abstain => empty_constr(1),
            DRep::NoConfidence => empty_constr(2),
        }
    }
}

impl ToPlutusData for Redeemer {
    fn to_plutus_data(&self) -> PlutusData {
        self.data.clone()
    }
}

impl ToPlutusData for PlutusData {
    fn to_plutus_data(&self) -> PlutusData {
        self.clone()
    }
}

impl ToPlutusData for TimeRange {
    fn to_plutus_data(&self) -> PlutusData {
        fn bound(bound: Option<u64>, is_lower: bool) -> PlutusData {
            match bound {
                Some(x) => wrap_multiple_with_constr(
                    0,
                    vec![
                        wrap_with_constr(1, x.to_plutus_data()),
                        // NOTE: Finite lower bounds are always inclusive, unlike upper bounds.
                        is_lower.to_plutus_data(),
                    ],
                ),
                None => wrap_multiple_with_constr(
                    0,
                    vec![
                        empty_constr(if is_lower { 0 } else { 2 }),
                        // NOTE: Infinite bounds are always exclusive, by convention.
                        true.to_plutus_data(),
                    ],
                ),
            }
        }

        wrap_multiple_with_constr(
            0,
            vec![
                bound(self.lower_bound, true),
                bound(self.upper_bound, false),
            ],
        )
    }
}

impl<'a> ToPlutusData
    for WithOptionDatum<'a, WithZeroAdaAsset<'a, WithWrappedTransactionId<'a, Vec<TxInInfo<'_>>>>>
{
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::Array(pallas_codec::utils::MaybeIndefArray::Def(
            self.0
                .0
                .0
                .iter()
                .map(|p| {
                    WithOptionDatum(&WithZeroAdaAsset(&WithWrappedTransactionId(p)))
                        .to_plutus_data()
                })
                .collect(),
        ))
    }
}

impl<'a> ToPlutusData for WithZeroAdaAsset<'a, WithWrappedTransactionId<'a, Vec<TxInInfo<'_>>>> {
    fn to_plutus_data(&self) -> PlutusData {
        PlutusData::Array({
            pallas_codec::utils::MaybeIndefArray::Def(
                self.0
                    .0
                    .iter()
                    .map(|p| WithZeroAdaAsset(&WithWrappedTransactionId(p)).to_plutus_data())
                    .collect(),
            )
        })
    }
}

impl<'a> ToPlutusData for WithZeroAdaAsset<'a, WithWrappedTransactionId<'a, TxInInfo<'_>>> {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                WithWrappedTransactionId(&self.0.0.out_ref).to_plutus_data(),
                WithZeroAdaAsset(&self.0.0.resolved).to_plutus_data(),
            ],
        )
    }
}

impl<'a> ToPlutusData
    for WithOptionDatum<'a, WithZeroAdaAsset<'a, WithWrappedTransactionId<'a, TxInInfo<'_>>>>
{
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                WithWrappedTransactionId(&self.0.0.0.out_ref).to_plutus_data(),
                WithOptionDatum(&WithZeroAdaAsset(&self.0.0.0.resolved)).to_plutus_data(),
            ],
        )
    }
}

impl ToPlutusData for TxInInfo<'_> {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                self.out_ref.to_plutus_data(),
                self.resolved.to_plutus_data(),
            ],
        )
    }
}

// NOTE: This is a _small_ abuse of the 'WithWrappedTransactionId'. We know the
// wrapped is needed for V1 and V2, and it also appears that for V1 and V2, the
// certifying purpose mustn't include the certificate index. So, we also
// short-circuit it here.
impl ToPlutusData for WithWrappedTransactionId<'_, ScriptPurpose> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            ScriptPurpose::Minting(policy_id) => wrap_with_constr(0, policy_id.to_plutus_data()),
            ScriptPurpose::Spending(out_ref, ()) => {
                wrap_with_constr(1, WithWrappedTransactionId(out_ref).to_plutus_data())
            }
            ScriptPurpose::Rewarding(stake_credential) => wrap_with_constr(
                2,
                WithWrappedStakeCredential(stake_credential).to_plutus_data(),
            ),
            ScriptPurpose::Certifying(_, dcert) => {
                wrap_with_constr(3, WithPartialCertificates(dcert).to_plutus_data())
            }
            purpose => {
                unreachable!("unsupported purpose for V1 or V2 script context: {purpose:?}")
            }
        }
    }
}

impl ToPlutusData for WithNeverRegistrationDeposit<'_, ScriptPurpose> {
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            ScriptPurpose::Minting(policy_id) => wrap_with_constr(0, policy_id.to_plutus_data()),
            ScriptPurpose::Spending(out_ref, ()) => wrap_with_constr(1, out_ref.to_plutus_data()),
            ScriptPurpose::Rewarding(stake_credential) => {
                wrap_with_constr(2, stake_credential.to_plutus_data())
            }
            ScriptPurpose::Certifying(ix, dcert) => wrap_multiple_with_constr(
                3,
                vec![
                    ix.to_plutus_data(),
                    WithNeverRegistrationDeposit(dcert).to_plutus_data(),
                ],
            ),
            ScriptPurpose::Voting(voter) => {
                wrap_multiple_with_constr(4, vec![voter.to_plutus_data()])
            }
            ScriptPurpose::Proposing(ix, procedure) => {
                wrap_multiple_with_constr(5, vec![ix.to_plutus_data(), procedure.to_plutus_data()])
            }
        }
    }
}

impl ToPlutusData for ProposalProcedure {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                self.deposit.to_plutus_data(),
                Address::from_bytes(&self.reward_account)
                    .unwrap()
                    .to_plutus_data(),
                self.gov_action.to_plutus_data(),
            ],
        )
    }
}

impl<T> ToPlutusData for Nullable<T>
where
    T: ToPlutusData + Clone,
{
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            Nullable::Some(t) => wrap_with_constr(0, t.to_plutus_data()),
            Nullable::Null | Nullable::Undefined => empty_constr(1),
        }
    }
}

impl ToPlutusData for GovActionId {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_multiple_with_constr(
            0,
            vec![
                self.transaction_id.to_plutus_data(),
                self.action_index.to_plutus_data(),
            ],
        )
    }
}

impl ToPlutusData for ProtocolParamUpdate {
    fn to_plutus_data(&self) -> PlutusData {
        let mut pparams = Vec::with_capacity(30);

        let mut push = |ix: usize, p: PlutusData| {
            pparams.push((ix.to_plutus_data(), p));
        };

        if let Some(p) = self.minfee_a {
            push(0, p.to_plutus_data());
        }

        if let Some(p) = self.minfee_b {
            push(1, p.to_plutus_data());
        }

        if let Some(p) = self.max_block_body_size {
            push(2, p.to_plutus_data());
        }

        if let Some(p) = self.max_transaction_size {
            push(3, p.to_plutus_data());
        }

        if let Some(p) = self.max_block_header_size {
            push(4, p.to_plutus_data());
        }

        if let Some(p) = self.key_deposit {
            push(5, p.to_plutus_data());
        }

        if let Some(p) = self.pool_deposit {
            push(6, p.to_plutus_data());
        }

        if let Some(p) = self.maximum_epoch {
            push(7, p.to_plutus_data());
        }

        if let Some(p) = self.desired_number_of_stake_pools {
            push(8, p.to_plutus_data());
        }

        if let Some(ref p) = self.pool_pledge_influence {
            push(9, WithArrayRational(p).to_plutus_data());
        }

        if let Some(ref p) = self.expansion_rate {
            push(10, WithArrayRational(p).to_plutus_data());
        }

        if let Some(ref p) = self.treasury_growth_rate {
            push(11, WithArrayRational(p).to_plutus_data());
        }

        if let Some(p) = self.min_pool_cost {
            push(16, p.to_plutus_data());
        }

        if let Some(p) = self.ada_per_utxo_byte {
            push(17, p.to_plutus_data());
        }

        if let Some(ref p) = self.cost_models_for_script_languages {
            push(18, p.to_plutus_data());
        }

        if let Some(ref p) = self.execution_costs {
            push(19, p.to_plutus_data());
        }

        if let Some(p) = self.max_tx_ex_units {
            push(20, p.to_plutus_data());
        }

        if let Some(p) = self.max_block_ex_units {
            push(21, p.to_plutus_data());
        }

        if let Some(p) = self.max_value_size {
            push(22, p.to_plutus_data());
        }

        if let Some(p) = self.collateral_percentage {
            push(23, p.to_plutus_data());
        }

        if let Some(p) = self.max_collateral_inputs {
            push(24, p.to_plutus_data());
        }

        if let Some(ref p) = self.pool_voting_thresholds {
            push(25, p.to_plutus_data());
        }

        if let Some(ref p) = self.drep_voting_thresholds {
            push(26, p.to_plutus_data());
        }

        if let Some(p) = self.min_committee_size {
            push(27, p.to_plutus_data());
        }

        if let Some(p) = self.committee_term_limit {
            push(28, p.to_plutus_data());
        }

        if let Some(p) = self.governance_action_validity_period {
            push(29, p.to_plutus_data());
        }

        if let Some(p) = self.governance_action_deposit {
            push(30, p.to_plutus_data());
        }

        if let Some(p) = self.drep_deposit {
            push(31, p.to_plutus_data());
        }

        if let Some(p) = self.drep_inactivity_period {
            push(32, p.to_plutus_data());
        }

        if let Some(ref p) = self.minfee_refscript_cost_per_byte {
            push(33, WithArrayRational(p).to_plutus_data());
        }

        Data::map(pparams)
    }
}

impl ToPlutusData for CostModels {
    fn to_plutus_data(&self) -> PlutusData {
        let mut models: BTreeMap<u64, &Vec<i64>> =
            self.unknown.iter().map(|(k, v)| (*k, v)).collect();
        if let Some(ref v1) = self.plutus_v1 {
            models.insert(0, v1);
        }
        if let Some(ref v2) = self.plutus_v2 {
            models.insert(1, v2);
        }
        if let Some(ref v3) = self.plutus_v3 {
            models.insert(2, v3);
        }
        Data::map(
            models
                .into_iter()
                .map(|(lang, params)| (lang.to_plutus_data(), params.to_plutus_data()))
                .collect(),
        )
    }
}

impl ToPlutusData for PoolVotingThresholds {
    fn to_plutus_data(&self) -> PlutusData {
        vec![
            WithArrayRational(&self.motion_no_confidence).to_plutus_data(),
            WithArrayRational(&self.committee_normal).to_plutus_data(),
            WithArrayRational(&self.committee_no_confidence).to_plutus_data(),
            WithArrayRational(&self.hard_fork_initiation).to_plutus_data(),
            WithArrayRational(&self.security_voting_threshold).to_plutus_data(),
        ]
        .to_plutus_data()
    }
}

impl ToPlutusData for DRepVotingThresholds {
    fn to_plutus_data(&self) -> PlutusData {
        vec![
            WithArrayRational(&self.motion_no_confidence).to_plutus_data(),
            WithArrayRational(&self.committee_normal).to_plutus_data(),
            WithArrayRational(&self.committee_no_confidence).to_plutus_data(),
            WithArrayRational(&self.update_constitution).to_plutus_data(),
            WithArrayRational(&self.hard_fork_initiation).to_plutus_data(),
            WithArrayRational(&self.pp_network_group).to_plutus_data(),
            WithArrayRational(&self.pp_economic_group).to_plutus_data(),
            WithArrayRational(&self.pp_technical_group).to_plutus_data(),
            WithArrayRational(&self.pp_governance_group).to_plutus_data(),
            WithArrayRational(&self.treasury_withdrawal).to_plutus_data(),
        ]
        .to_plutus_data()
    }
}

impl ToPlutusData for ExUnitPrices {
    fn to_plutus_data(&self) -> PlutusData {
        vec![
            WithArrayRational(&self.mem_price).to_plutus_data(),
            WithArrayRational(&self.step_price).to_plutus_data(),
        ]
        .to_plutus_data()
    }
}

impl ToPlutusData for ExUnits {
    fn to_plutus_data(&self) -> PlutusData {
        vec![self.mem.to_plutus_data(), self.steps.to_plutus_data()].to_plutus_data()
    }
}

impl ToPlutusData for GovAction {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            GovAction::ParameterChange(previous_action, params, guardrail) => {
                wrap_multiple_with_constr(
                    0,
                    vec![
                        previous_action.to_plutus_data(),
                        params.as_ref().to_plutus_data(),
                        guardrail.to_plutus_data(),
                    ],
                )
            }
            GovAction::HardForkInitiation(previous_action, version) => wrap_multiple_with_constr(
                1,
                vec![previous_action.to_plutus_data(), version.to_plutus_data()],
            ),
            GovAction::TreasuryWithdrawals(withdrawals, guardrail) => wrap_multiple_with_constr(
                2,
                vec![
                    KeyValuePairs::from(
                        withdrawals
                            .iter()
                            .map(|(reward_account, amount)| {
                                (
                                    Address::from_bytes(reward_account)
                                        .expect("Invalid stake address in treasury withdrawal?"),
                                    *amount,
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                    .to_plutus_data(),
                    guardrail.to_plutus_data(),
                ],
            ),
            GovAction::NoConfidence(previous_action) => {
                wrap_with_constr(3, previous_action.to_plutus_data())
            }
            GovAction::UpdateCommittee(previous_action, removed, added, quorum) => {
                wrap_multiple_with_constr(
                    4,
                    vec![
                        previous_action.to_plutus_data(),
                        removed.to_plutus_data(),
                        added.to_plutus_data(),
                        quorum.to_plutus_data(),
                    ],
                )
            }
            GovAction::NewConstitution(previous_action, constitution) => wrap_multiple_with_constr(
                5,
                vec![
                    previous_action.to_plutus_data(),
                    constitution.to_plutus_data(),
                ],
            ),
            GovAction::Information => empty_constr(6),
        }
    }
}

impl ToPlutusData for Constitution {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_with_constr(0, self.guardrail_script.to_plutus_data())
    }
}

impl ToPlutusData for RationalNumber {
    fn to_plutus_data(&self) -> PlutusData {
        (self.numerator, self.denominator).to_plutus_data()
    }
}

impl ToPlutusData for WithArrayRational<'_, RationalNumber> {
    fn to_plutus_data(&self) -> PlutusData {
        vec![self.0.numerator, self.0.denominator].to_plutus_data()
    }
}

impl ToPlutusData for WithWrappedStakeCredential<'_, Vec<(Address, Coin)>> {
    fn to_plutus_data(&self) -> PlutusData {
        self.0
            .iter()
            .map(|(reward_account, amount)| {
                (
                    wrap_with_constr(0, reward_account.to_plutus_data()),
                    *amount,
                )
            })
            .collect::<Vec<_>>()
            .to_plutus_data()
    }
}

impl ToPlutusData for WithWrappedStakeCredential<'_, KeyValuePairs<Address, Coin>> {
    fn to_plutus_data(&self) -> PlutusData {
        KeyValuePairs::from(
            self.0
                .iter()
                .map(|(reward_account, amount)| {
                    (
                        wrap_with_constr(0, reward_account.to_plutus_data()),
                        *amount,
                    )
                })
                .collect::<Vec<_>>(),
        )
        .to_plutus_data()
    }
}

impl ToPlutusData for WithWrappedStakeCredential<'_, StakeCredential> {
    fn to_plutus_data(&self) -> PlutusData {
        wrap_with_constr(0, self.0.to_plutus_data())
    }
}

impl ToPlutusData for Voter {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            Voter::ConstitutionalCommitteeScript(hash) => {
                wrap_with_constr(0, StakeCredential::ScriptHash(*hash).to_plutus_data())
            }
            Voter::ConstitutionalCommitteeKey(hash) => {
                wrap_with_constr(0, StakeCredential::AddrKeyhash(*hash).to_plutus_data())
            }
            Voter::DRepScript(hash) => {
                wrap_with_constr(1, StakeCredential::ScriptHash(*hash).to_plutus_data())
            }
            Voter::DRepKey(hash) => {
                wrap_with_constr(1, StakeCredential::AddrKeyhash(*hash).to_plutus_data())
            }
            Voter::StakePoolKey(hash) => wrap_with_constr(2, hash.to_plutus_data()),
        }
    }
}

impl ToPlutusData for VotingProcedure {
    fn to_plutus_data(&self) -> PlutusData {
        self.vote.to_plutus_data()
    }
}

impl ToPlutusData for Vote {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            Vote::No => empty_constr(0),
            Vote::Yes => empty_constr(1),
            Vote::Abstain => empty_constr(2),
        }
    }
}

impl<T> ToPlutusData for WithNeverRegistrationDeposit<'_, ScriptInfo<T>>
where
    T: ToPlutusData,
{
    fn to_plutus_data(&self) -> PlutusData {
        match self.0 {
            ScriptInfo::Minting(policy_id) => wrap_with_constr(0, policy_id.to_plutus_data()),
            ScriptInfo::Spending(out_ref, datum) => {
                wrap_multiple_with_constr(1, vec![out_ref.to_plutus_data(), datum.to_plutus_data()])
            }
            ScriptInfo::Rewarding(stake_credential) => {
                wrap_with_constr(2, stake_credential.to_plutus_data())
            }
            ScriptInfo::Certifying(ix, dcert) => wrap_multiple_with_constr(
                3,
                vec![
                    ix.to_plutus_data(),
                    WithNeverRegistrationDeposit(dcert).to_plutus_data(),
                ],
            ),
            ScriptInfo::Voting(voter) => wrap_multiple_with_constr(4, vec![voter.to_plutus_data()]),
            ScriptInfo::Proposing(ix, procedure) => {
                wrap_multiple_with_constr(5, vec![ix.to_plutus_data(), procedure.to_plutus_data()])
            }
        }
    }
}

impl ToPlutusData for TxInfo<'_> {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            TxInfo::V1(tx_info) => wrap_multiple_with_constr(
                0,
                vec![
                    WithOptionDatum(&WithZeroAdaAsset(&WithWrappedTransactionId(
                        &tx_info.inputs,
                    )))
                    .to_plutus_data(),
                    WithOptionDatum(&WithZeroAdaAsset(&tx_info.outputs)).to_plutus_data(),
                    WithZeroAdaAsset(&tx_info.fee).to_plutus_data(),
                    WithZeroAdaAsset(&tx_info.mint).to_plutus_data(),
                    WithPartialCertificates(&tx_info.certificates).to_plutus_data(),
                    WithWrappedStakeCredential(&tx_info.withdrawals).to_plutus_data(),
                    tx_info.valid_range.to_plutus_data(),
                    tx_info.signatories.to_plutus_data(),
                    tx_info.data.to_plutus_data(),
                    wrap_with_constr(0, tx_info.id.to_plutus_data()),
                ],
            ),
            TxInfo::V2(tx_info) => wrap_multiple_with_constr(
                0,
                vec![
                    WithZeroAdaAsset(&WithWrappedTransactionId(&tx_info.inputs)).to_plutus_data(),
                    WithZeroAdaAsset(&WithWrappedTransactionId(&tx_info.reference_inputs))
                        .to_plutus_data(),
                    WithZeroAdaAsset(&tx_info.outputs).to_plutus_data(),
                    WithZeroAdaAsset(&tx_info.fee).to_plutus_data(),
                    WithZeroAdaAsset(&tx_info.mint).to_plutus_data(),
                    WithPartialCertificates(&tx_info.certificates).to_plutus_data(),
                    WithWrappedStakeCredential(&tx_info.withdrawals).to_plutus_data(),
                    tx_info.valid_range.to_plutus_data(),
                    tx_info.signatories.to_plutus_data(),
                    WithWrappedTransactionId(&tx_info.redeemers).to_plutus_data(),
                    tx_info.data.to_plutus_data(),
                    wrap_with_constr(0, tx_info.id.to_plutus_data()),
                ],
            ),
            TxInfo::V3(tx_info) => wrap_multiple_with_constr(
                0,
                vec![
                    tx_info.inputs.to_plutus_data(),
                    tx_info.reference_inputs.to_plutus_data(),
                    tx_info.outputs.to_plutus_data(),
                    tx_info.fee.to_plutus_data(),
                    tx_info.mint.to_plutus_data(),
                    WithNeverRegistrationDeposit(&tx_info.certificates).to_plutus_data(),
                    tx_info.withdrawals.to_plutus_data(),
                    tx_info.valid_range.to_plutus_data(),
                    tx_info.signatories.to_plutus_data(),
                    WithNeverRegistrationDeposit(&tx_info.redeemers).to_plutus_data(),
                    tx_info.data.to_plutus_data(),
                    tx_info.id.to_plutus_data(),
                    tx_info.votes.to_plutus_data(),
                    tx_info.proposal_procedures.to_plutus_data(),
                    tx_info.current_treasury_amount.to_plutus_data(),
                    tx_info.treasury_donation.to_plutus_data(),
                ],
            ),
        }
    }
}

impl ToPlutusData for ScriptContext<'_> {
    fn to_plutus_data(&self) -> PlutusData {
        match self {
            ScriptContext::V1V2 { tx_info, purpose } => wrap_multiple_with_constr(
                0,
                vec![
                    tx_info.to_plutus_data(),
                    WithWrappedTransactionId(purpose.as_ref()).to_plutus_data(),
                ],
            ),
            ScriptContext::V3 {
                tx_info,
                redeemer,
                purpose,
            } => wrap_multiple_with_constr(
                0,
                vec![
                    tx_info.to_plutus_data(),
                    redeemer.to_plutus_data(),
                    WithNeverRegistrationDeposit(purpose.as_ref()).to_plutus_data(),
                ],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::minicbor;
    use pallas_crypto::hash::Hasher;

    #[test]
    fn a_reference_native_script_hashes_its_bytes_as_written() {
        // [0, [_ 5, 0]]: InvalidHereafter(0) as an indefinite-length array,
        // whose re-encoding is the definite [5, 0].
        let written = [0x9f, 0x05, 0x00, 0xff];
        let mut cbor = vec![0x82, 0x00];
        cbor.extend_from_slice(&written);
        let script: ScriptRef = minicbor::decode(&cbor).unwrap();

        let committed = Hasher::<224>::hash_tagged(&written, 0);
        assert_eq!(script.to_plutus_data(), committed.to_plutus_data());
        assert_ne!(
            Hasher::<224>::hash_tagged(&[0x82, 0x05, 0x00], 0),
            committed,
            "the re-encoding hashes differently"
        );
    }

    #[test]
    fn a_reference_native_script_built_in_code_hashes_its_encoding() {
        let built = pallas_primitives::conway::NativeScript::InvalidHereafter(0);
        let script = ScriptRef::NativeScript(KeepRaw::from(built));

        assert_eq!(
            script.to_plutus_data(),
            Hasher::<224>::hash_tagged(&[0x82, 0x05, 0x00], 0).to_plutus_data()
        );
    }

    #[test]
    fn partial_certificates_wrap_stake_credential_in_staking_hash() {
        let cred = StakeCredential::ScriptHash(Hash::new([0x42; 28]));
        let pool = Hash::new([0x99; 28]);
        let wrapped = WithWrappedStakeCredential(&cred).to_plutus_data();
        assert_eq!(wrapped, wrap_with_constr(0, cred.to_plutus_data()));

        for (cert, tag, expected_fields) in [
            (
                Certificate::StakeRegistration(cred.clone()),
                0,
                vec![wrapped.clone()],
            ),
            (
                Certificate::Reg(cred.clone(), 2_000_000),
                0,
                vec![wrapped.clone()],
            ),
            (
                Certificate::StakeDeregistration(cred.clone()),
                1,
                vec![wrapped.clone()],
            ),
            (
                Certificate::UnReg(cred.clone(), 2_000_000),
                1,
                vec![wrapped.clone()],
            ),
            (
                Certificate::StakeDelegation(cred.clone(), pool),
                2,
                vec![wrapped, pool.to_plutus_data()],
            ),
        ] {
            assert_eq!(
                WithPartialCertificates(&cert).to_plutus_data(),
                wrap_multiple_with_constr(tag, expected_fields),
                "cert={cert:?}"
            );
        }

        // Rewarding purpose wraps the credential the same way.
        assert_eq!(
            WithWrappedTransactionId(&ScriptPurpose::Rewarding(cred.clone())).to_plutus_data(),
            wrap_with_constr(2, WithWrappedStakeCredential(&cred).to_plutus_data())
        );
    }

    #[test]
    fn cost_models_and_pparam_update_encode_key_18_sorted_by_language() {
        let empty = CostModels {
            plutus_v1: None,
            plutus_v2: None,
            plutus_v3: None,
            unknown: BTreeMap::new(),
        };
        assert_eq!(empty.to_plutus_data(), Data::map(vec![]));

        // Known language fields override duplicates in `unknown`, and output is sorted.
        let models = CostModels {
            plutus_v1: Some(vec![10, -5]),
            plutus_v2: Some(vec![20]),
            plutus_v3: Some(vec![30, 0, -1]),
            unknown: BTreeMap::from([(1, vec![999]), (5, vec![50, 51]), (3, vec![33])]),
        };
        let expected_models = Data::map(vec![
            (0_u64.to_plutus_data(), vec![10_i64, -5].to_plutus_data()),
            (1_u64.to_plutus_data(), vec![20_i64].to_plutus_data()),
            (2_u64.to_plutus_data(), vec![30_i64, 0, -1].to_plutus_data()),
            (3_u64.to_plutus_data(), vec![33_i64].to_plutus_data()),
            (5_u64.to_plutus_data(), vec![50_i64, 51].to_plutus_data()),
        ]);
        assert_eq!(models.to_plutus_data(), expected_models);

        let update = ProtocolParamUpdate {
            minfee_a: None,
            minfee_b: None,
            max_block_body_size: None,
            max_transaction_size: None,
            max_block_header_size: None,
            key_deposit: None,
            pool_deposit: None,
            maximum_epoch: None,
            desired_number_of_stake_pools: None,
            pool_pledge_influence: None,
            expansion_rate: None,
            treasury_growth_rate: None,
            min_pool_cost: None,
            ada_per_utxo_byte: Some(4310),
            cost_models_for_script_languages: Some(models),
            execution_costs: Some(ExUnitPrices {
                mem_price: RationalNumber {
                    numerator: 1,
                    denominator: 2,
                },
                step_price: RationalNumber {
                    numerator: 3,
                    denominator: 4,
                },
            }),
            max_tx_ex_units: None,
            max_block_ex_units: None,
            max_value_size: None,
            collateral_percentage: None,
            max_collateral_inputs: None,
            pool_voting_thresholds: None,
            drep_voting_thresholds: None,
            min_committee_size: None,
            committee_term_limit: None,
            governance_action_validity_period: None,
            governance_action_deposit: None,
            drep_deposit: None,
            drep_inactivity_period: None,
            minfee_refscript_cost_per_byte: None,
        };
        let PlutusData::Map(KeyValuePairs::Def(entries)) = update.to_plutus_data() else {
            panic!("expected definite map");
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].0, 17_usize.to_plutus_data());
        assert_eq!(entries[1], (18_usize.to_plutus_data(), expected_models));
        assert_eq!(entries[2].0, 19_usize.to_plutus_data());
    }

    #[test]
    fn value_to_plutus_data_drops_zero_quantities_and_empty_policies() {
        let zero: PositiveCoin = pallas_codec::minicbor::decode(&[0x00]).unwrap();
        let pos = PositiveCoin::try_from(7).unwrap();
        let p1 = Hash::new([1; 28]);
        let p2 = Hash::new([2; 28]);
        let p3 = Hash::new([3; 28]);
        let a_zero = Bytes::from(b"zero".to_vec());
        let a_pos = Bytes::from(b"pos".to_vec());

        let mixed = Value::Multiasset(
            1_000_000,
            BTreeMap::from([
                (
                    p1,
                    BTreeMap::from([(a_zero.clone(), zero), (a_pos.clone(), pos)]),
                ),
                (p2, BTreeMap::from([(a_zero.clone(), zero)])),
                (p3, BTreeMap::new()),
            ]),
        );
        let expected_mixed = Value::Multiasset(
            1_000_000,
            BTreeMap::from([(p1, BTreeMap::from([(a_pos, pos)]))]),
        );
        assert_eq!(mixed.to_plutus_data(), expected_mixed.to_plutus_data());
        assert_eq!(
            WithZeroAdaAsset(&mixed).to_plutus_data(),
            WithZeroAdaAsset(&expected_mixed).to_plutus_data()
        );

        for coin in [0_u64, 1_500_000] {
            let all_zero = Value::Multiasset(
                coin,
                BTreeMap::from([(p2, BTreeMap::from([(a_zero.clone(), zero)]))]),
            );
            assert_eq!(
                all_zero.to_plutus_data(),
                Value::Coin(coin).to_plutus_data()
            );
            assert_eq!(
                WithZeroAdaAsset(&all_zero).to_plutus_data(),
                WithZeroAdaAsset(&Value::Coin(coin)).to_plutus_data()
            );
        }
    }
}
