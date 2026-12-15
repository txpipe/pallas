//! Ledger primitives and cbor codec for the Conway era
//!
//! Handcrafted, idiomatic rust artifacts based on based on the [Conway CDDL](https://github.com/IntersectMBO/cardano-ledger/blob/master/eras/conway/impl/cddl-files/conway.cddl) file in IntersectMBO repo.

use serde::{Deserialize, Serialize};

use pallas_codec::minicbor::{self, Decode, Encode};

pub use pallas_codec::codec_by_datatype;

pub use crate::{
    AddrKeyhash, AssetName, Bytes, Coin, CostModel, DnsName, Epoch, ExUnits, GenesisDelegateHash,
    Genesishash, Hash, IPv4, IPv6, KeepRaw, Metadata, Metadatum, MetadatumLabel, NetworkId,
    NonEmptySet, NonZeroInt, Nonce, NonceVariant, Nullable, PlutusScript, PolicyId, PoolKeyhash,
    PoolMetadata, PoolMetadataHash, Port, PositiveCoin, PositiveInterval, ProtocolVersion,
    RationalNumber, Relay, RewardAccount, ScriptHash, Set, StakeCredential, TransactionIndex,
    TransactionInput, UnitInterval, VrfCert, VrfKeyhash, plutus_data::*,
};

use crate::BTreeMap;

use crate::babbage;

pub use crate::babbage::HeaderBody;

pub use crate::babbage::OperationalCert;

pub use crate::babbage::Header;

pub type Multiasset<A> = BTreeMap<PolicyId, BTreeMap<AssetName, A>>;

pub type Mint = Multiasset<NonZeroInt>;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub enum Value {
    Coin(Coin),
    Multiasset(Coin, Multiasset<PositiveCoin>),
}

crate::alonzo::value_codec!(Value);

pub use crate::alonzo::TransactionOutput as LegacyTransactionOutput;

pub type Withdrawals = BTreeMap<RewardAccount, Coin>;

pub type RequiredSigners = NonEmptySet<AddrKeyhash>;

#[derive(Encode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
#[cbor(flat)]
pub enum Certificate {
    #[n(0)]
    StakeRegistration(#[n(0)] StakeCredential),
    #[n(1)]
    StakeDeregistration(#[n(0)] StakeCredential),
    #[n(2)]
    StakeDelegation(#[n(0)] StakeCredential, #[n(1)] PoolKeyhash),
    #[n(3)]
    PoolRegistration {
        #[n(0)]
        operator: PoolKeyhash,
        #[n(1)]
        vrf_keyhash: VrfKeyhash,
        #[n(2)]
        pledge: Coin,
        #[n(3)]
        cost: Coin,
        #[n(4)]
        margin: UnitInterval,
        #[n(5)]
        reward_account: RewardAccount,
        #[n(6)]
        pool_owners: Set<AddrKeyhash>,
        #[n(7)]
        relays: Vec<Relay>,
        #[n(8)]
        pool_metadata: Option<PoolMetadata>,
    },
    #[n(4)]
    PoolRetirement(#[n(0)] PoolKeyhash, #[n(1)] Epoch),

    #[n(7)]
    Reg(#[n(0)] StakeCredential, #[n(1)] Coin),
    #[n(8)]
    UnReg(#[n(0)] StakeCredential, #[n(1)] Coin),
    #[n(9)]
    VoteDeleg(#[n(0)] StakeCredential, #[n(1)] DRep),
    #[n(10)]
    StakeVoteDeleg(#[n(0)] StakeCredential, #[n(1)] PoolKeyhash, #[n(2)] DRep),
    #[n(11)]
    StakeRegDeleg(#[n(0)] StakeCredential, #[n(1)] PoolKeyhash, #[n(2)] Coin),
    #[n(12)]
    VoteRegDeleg(#[n(0)] StakeCredential, #[n(1)] DRep, #[n(2)] Coin),
    #[n(13)]
    StakeVoteRegDeleg(
        #[n(0)] StakeCredential,
        #[n(1)] PoolKeyhash,
        #[n(2)] DRep,
        #[n(3)] Coin,
    ),

    #[n(14)]
    AuthCommitteeHot(
        #[n(0)] CommitteeColdCredential,
        #[n(1)] CommitteeHotCredential,
    ),
    #[n(15)]
    ResignCommitteeCold(#[n(0)] CommitteeColdCredential, #[n(1)] Option<Anchor>),
    #[n(16)]
    RegDRepCert(#[n(0)] DRepCredential, #[n(1)] Coin, #[n(2)] Option<Anchor>),
    #[n(17)]
    UnRegDRepCert(#[n(0)] DRepCredential, #[n(1)] Coin),
    #[n(18)]
    UpdateDRepCert(#[n(0)] DRepCredential, #[n(1)] Option<Anchor>),
}

crate::flat_enum::decode_flat_enum!(Certificate,
    0 => StakeRegistration(credential),
    1 => StakeDeregistration(credential),
    2 => StakeDelegation(credential, pool),
    3 => PoolRegistration { operator, vrf_keyhash, pledge, cost, margin, reward_account, pool_owners, relays, pool_metadata },
    4 => PoolRetirement(pool, epoch),
    7 => Reg(credential, deposit),
    8 => UnReg(credential, deposit),
    9 => VoteDeleg(credential, drep),
    10 => StakeVoteDeleg(credential, pool, drep),
    11 => StakeRegDeleg(credential, pool, deposit),
    12 => VoteRegDeleg(credential, drep, deposit),
    13 => StakeVoteRegDeleg(credential, pool, drep, deposit),
    14 => AuthCommitteeHot(cold, hot),
    15 => ResignCommitteeCold(cold, anchor),
    16 => RegDRepCert(credential, deposit, anchor),
    17 => UnRegDRepCert(credential, deposit),
    18 => UpdateDRepCert(credential, anchor),
);

#[derive(Encode, Serialize, Deserialize, Debug, PartialEq, PartialOrd, Eq, Ord, Clone)]
#[cbor(flat)]
pub enum DRep {
    #[n(0)]
    Key(#[n(0)] AddrKeyhash),
    #[n(1)]
    Script(#[n(0)] ScriptHash),
    #[n(2)]
    Abstain,
    #[n(3)]
    NoConfidence,
}

crate::flat_enum::decode_flat_enum!(DRep,
    0 => Key(hash),
    1 => Script(hash),
    2 => Abstain,
    3 => NoConfidence,
);

pub type DRepCredential = StakeCredential;

pub type CommitteeColdCredential = StakeCredential;

pub type CommitteeHotCredential = StakeCredential;

#[derive(
    Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone, PartialOrd, Ord, Hash,
)]
#[cbor(index_only)]
pub enum Language {
    #[n(0)]
    PlutusV1,

    #[n(1)]
    PlutusV2,

    #[n(2)]
    PlutusV3,
}

#[deprecated(since = "0.31.0", note = "use `CostModels` instead")]
pub type CostMdls = CostModels;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct CostModels {
    pub plutus_v1: Option<CostModel>,

    pub plutus_v2: Option<CostModel>,

    pub plutus_v3: Option<CostModel>,

    pub unknown: BTreeMap<u64, CostModel>,
}

impl<'b, C> minicbor::Decode<'b, C> for CostModels {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let models: BTreeMap<u64, CostModel> = d.decode_with(ctx)?;

        let mut plutus_v1 = None;
        let mut plutus_v2 = None;
        let mut plutus_v3 = None;
        let mut unknown: Vec<(u64, CostModel)> = Vec::new();

        for (k, v) in models.iter() {
            match k {
                0 => plutus_v1 = Some(v.clone()),
                1 => plutus_v2 = Some(v.clone()),
                2 => plutus_v3 = Some(v.clone()),
                _ => unknown.push((*k, v.clone())),
            }
        }

        Ok(Self {
            plutus_v1,
            plutus_v2,
            plutus_v3,
            unknown: unknown.into_iter().collect(),
        })
    }
}

impl<Ctx> minicbor::Encode<Ctx> for CostModels {
    fn encode<__W777>(
        &self,
        e: &mut minicbor::Encoder<__W777>,
        ctx: &mut Ctx,
    ) -> Result<(), minicbor::encode::Error<__W777::Error>>
    where
        __W777: minicbor::encode::Write,
    {
        let named = [
            (0u64, &self.plutus_v1),
            (1, &self.plutus_v2),
            (2, &self.plutus_v3),
        ];

        let present =
            named.iter().filter(|(_, model)| model.is_some()).count() + self.unknown.len();
        e.map(present as u64)?;

        for (key, model) in named {
            if let Some(model) = model {
                e.u64(key)?.encode_with(model, ctx)?;
            }
        }

        for (key, model) in &self.unknown {
            e.u64(*key)?.encode_with(model, ctx)?;
        }

        Ok(())
    }
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
#[cbor(map)]
pub struct ProtocolParamUpdate {
    #[n(0)]
    pub minfee_a: Option<u64>,
    #[n(1)]
    pub minfee_b: Option<u64>,
    #[n(2)]
    pub max_block_body_size: Option<u64>,
    #[n(3)]
    pub max_transaction_size: Option<u64>,
    #[n(4)]
    pub max_block_header_size: Option<u64>,
    #[n(5)]
    pub key_deposit: Option<Coin>,
    #[n(6)]
    pub pool_deposit: Option<Coin>,
    #[n(7)]
    pub maximum_epoch: Option<Epoch>,
    #[n(8)]
    pub desired_number_of_stake_pools: Option<u64>,
    #[n(9)]
    pub pool_pledge_influence: Option<RationalNumber>,
    #[n(10)]
    pub expansion_rate: Option<UnitInterval>,
    #[n(11)]
    pub treasury_growth_rate: Option<UnitInterval>,

    #[n(16)]
    pub min_pool_cost: Option<Coin>,
    #[n(17)]
    pub ada_per_utxo_byte: Option<Coin>,
    #[n(18)]
    pub cost_models_for_script_languages: Option<CostModels>,
    #[n(19)]
    pub execution_costs: Option<ExUnitPrices>,
    #[n(20)]
    pub max_tx_ex_units: Option<ExUnits>,
    #[n(21)]
    pub max_block_ex_units: Option<ExUnits>,
    #[n(22)]
    pub max_value_size: Option<u64>,
    #[n(23)]
    pub collateral_percentage: Option<u64>,
    #[n(24)]
    pub max_collateral_inputs: Option<u64>,

    #[n(25)]
    pub pool_voting_thresholds: Option<PoolVotingThresholds>,
    #[n(26)]
    pub drep_voting_thresholds: Option<DRepVotingThresholds>,
    #[n(27)]
    pub min_committee_size: Option<u64>,
    #[n(28)]
    pub committee_term_limit: Option<Epoch>,
    #[n(29)]
    pub governance_action_validity_period: Option<Epoch>,
    #[n(30)]
    pub governance_action_deposit: Option<Coin>,
    #[n(31)]
    pub drep_deposit: Option<Coin>,
    #[n(32)]
    pub drep_inactivity_period: Option<Epoch>,
    #[n(33)]
    pub minfee_refscript_cost_per_byte: Option<UnitInterval>,
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct Update {
    #[n(0)]
    pub proposed_protocol_parameter_updates: BTreeMap<Genesishash, ProtocolParamUpdate>,

    #[n(1)]
    pub epoch: Epoch,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct PoolVotingThresholds {
    #[n(0)]
    pub motion_no_confidence: UnitInterval,
    #[n(1)]
    pub committee_normal: UnitInterval,
    #[n(2)]
    pub committee_no_confidence: UnitInterval,
    #[n(3)]
    pub hard_fork_initiation: UnitInterval,
    #[n(4)]
    pub security_voting_threshold: UnitInterval,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct DRepVotingThresholds {
    #[n(0)]
    pub motion_no_confidence: UnitInterval,
    #[n(1)]
    pub committee_normal: UnitInterval,
    #[n(2)]
    pub committee_no_confidence: UnitInterval,
    #[n(3)]
    pub update_constitution: UnitInterval,
    #[n(4)]
    pub hard_fork_initiation: UnitInterval,
    #[n(5)]
    pub pp_network_group: UnitInterval,
    #[n(6)]
    pub pp_economic_group: UnitInterval,
    #[n(7)]
    pub pp_technical_group: UnitInterval,
    #[n(8)]
    pub pp_governance_group: UnitInterval,
    #[n(9)]
    pub treasury_withdrawal: UnitInterval,
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Clone)]
#[cbor(map)]
pub struct TransactionBody<'a> {
    #[n(0)]
    pub inputs: Set<TransactionInput>,

    #[b(1)]
    pub outputs: Vec<TransactionOutput<'a>>,

    #[n(2)]
    pub fee: Coin,

    #[n(3)]
    pub ttl: Option<u64>,

    #[n(4)]
    pub certificates: Option<NonEmptySet<Certificate>>,

    #[n(5)]
    pub withdrawals: Option<BTreeMap<RewardAccount, Coin>>,

    #[n(7)]
    pub auxiliary_data_hash: Option<Hash<32>>,

    #[n(8)]
    pub validity_interval_start: Option<u64>,

    #[n(9)]
    pub mint: Option<Multiasset<NonZeroInt>>,

    #[n(11)]
    pub script_data_hash: Option<Hash<32>>,

    #[n(13)]
    pub collateral: Option<NonEmptySet<TransactionInput>>,

    #[n(14)]
    pub required_signers: Option<RequiredSigners>,

    #[n(15)]
    pub network_id: Option<NetworkId>,

    #[n(16)]
    pub collateral_return: Option<TransactionOutput<'a>>,

    #[n(17)]
    pub total_collateral: Option<Coin>,

    #[n(18)]
    pub reference_inputs: Option<NonEmptySet<TransactionInput>>,

    // -- NEW IN CONWAY
    #[n(19)]
    pub voting_procedures: Option<VotingProcedures>,

    #[n(20)]
    pub proposal_procedures: Option<NonEmptySet<ProposalProcedure>>,

    #[n(21)]
    pub treasury_value: Option<Coin>,

    #[n(22)]
    pub donation: Option<PositiveCoin>,
}

#[deprecated(since = "1.0.0-alpha", note = "use `TransactionBody` instead")]
pub type MintedTransactionBody<'a> = TransactionBody<'a>;

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
#[cbor(index_only)]
pub enum Vote {
    #[n(0)]
    No,
    #[n(1)]
    Yes,
    #[n(2)]
    Abstain,
}

pub type VotingProcedures = BTreeMap<Voter, BTreeMap<GovActionId, VotingProcedure>>;

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct VotingProcedure {
    #[n(0)]
    pub vote: Vote,
    #[n(1)]
    // The ledger reads this field at its position, so an absent value is
    // written as a null instead of being left out.
    #[cbor(
        encode_with = "minicbor::Encode::encode",
        is_nil = "pallas_codec::utils::never_nil"
    )]
    pub anchor: Option<Anchor>,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct ProposalProcedure {
    #[n(0)]
    pub deposit: Coin,
    #[n(1)]
    pub reward_account: RewardAccount,
    #[n(2)]
    pub gov_action: GovAction,
    #[n(3)]
    pub anchor: Anchor,
}

#[derive(Encode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
#[cbor(flat)]
pub enum GovAction {
    #[n(0)]
    ParameterChange(
        #[n(0)] Option<GovActionId>,
        #[n(1)] Box<ProtocolParamUpdate>,
        #[n(2)] Option<ScriptHash>,
    ),
    #[n(1)]
    HardForkInitiation(#[n(0)] Option<GovActionId>, #[n(1)] ProtocolVersion),
    #[n(2)]
    TreasuryWithdrawals(
        #[n(0)] BTreeMap<RewardAccount, Coin>,
        #[n(1)] Option<ScriptHash>,
    ),
    #[n(3)]
    NoConfidence(#[n(0)] Option<GovActionId>),
    #[n(4)]
    UpdateCommittee(
        #[n(0)] Option<GovActionId>,
        #[n(1)] Set<CommitteeColdCredential>,
        #[n(2)] BTreeMap<CommitteeColdCredential, Epoch>,
        #[n(3)] UnitInterval,
    ),
    #[n(5)]
    NewConstitution(#[n(0)] Option<GovActionId>, #[n(1)] Constitution),
    #[n(6)]
    Information,
}

crate::flat_enum::decode_flat_enum!(GovAction,
    0 => ParameterChange(previous, update, policy),
    1 => HardForkInitiation(previous, version: crate::protocol_version::decode),
    2 => TreasuryWithdrawals(withdrawals, policy),
    3 => NoConfidence(previous),
    4 => UpdateCommittee(previous, removed, added, threshold),
    5 => NewConstitution(previous, constitution),
    6 => Information,
);

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct Constitution {
    #[n(0)]
    pub anchor: Anchor,
    #[n(1)]
    // The ledger reads this field at its position, so an absent value is
    // written as a null instead of being left out.
    #[cbor(
        encode_with = "minicbor::Encode::encode",
        is_nil = "pallas_codec::utils::never_nil"
    )]
    pub guardrail_script: Option<ScriptHash>,
}

#[derive(Encode, Serialize, Deserialize, Debug, PartialEq, PartialOrd, Eq, Ord, Clone)]
#[cbor(flat)]
pub enum Voter {
    #[n(1)]
    ConstitutionalCommitteeScript(#[n(0)] ScriptHash),
    #[n(0)]
    ConstitutionalCommitteeKey(#[n(0)] AddrKeyhash),
    #[n(3)]
    DRepScript(#[n(0)] ScriptHash),
    #[n(2)]
    DRepKey(#[n(0)] AddrKeyhash),
    #[n(4)]
    StakePoolKey(#[n(0)] AddrKeyhash),
}

crate::flat_enum::decode_flat_enum!(Voter,
    0 => ConstitutionalCommitteeKey(hash),
    1 => ConstitutionalCommitteeScript(hash),
    2 => DRepKey(hash),
    3 => DRepScript(hash),
    4 => StakePoolKey(hash),
);

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, PartialOrd, Eq, Ord, Clone)]
pub struct Anchor {
    #[n(0)]
    #[cbor(decode_with = "pallas_codec::utils::decode_text_def_or_indef")]
    pub url: String,
    #[n(1)]
    pub content_hash: Hash<32>,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone, PartialOrd, Ord)]
pub struct GovActionId {
    #[n(0)]
    pub transaction_id: Hash<32>,
    #[n(1)]
    pub action_index: u32,
}

pub type PostAlonzoTransactionOutput<'b> =
    babbage::GenPostAlonzoTransactionOutput<'b, Value, ScriptRef<'b>>;

#[deprecated(
    since = "1.0.0-alpha",
    note = "use `PostAlonzoTransactionOutput` instead"
)]
pub type MintedPostAlonzoTransactionOutput<'b> = PostAlonzoTransactionOutput<'b>;

pub type TransactionOutput<'b> = babbage::GenTransactionOutput<'b, PostAlonzoTransactionOutput<'b>>;

// FIXME: Repeated since macro does not handle type generics yet.
codec_by_datatype! {
    TransactionOutput<'b>,
    Array | ArrayIndef => Legacy,
    Map | MapIndef => PostAlonzo,
    ()
}

#[deprecated(since = "1.0.0-alpha", note = "use `TransactionOutput` instead")]
pub type MintedTransactionOutput<'b> = TransactionOutput<'b>;

pub use crate::alonzo::VKeyWitness;

pub use crate::alonzo::NativeScript;

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct ExUnitPrices {
    #[n(0)]
    pub mem_price: RationalNumber,

    #[n(1)]
    pub step_price: RationalNumber,
}

#[derive(
    Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone, Copy, PartialOrd, Ord,
)]
#[cbor(index_only)]
pub enum RedeemerTag {
    #[n(0)]
    Spend,
    #[n(1)]
    Mint,
    #[n(2)]
    Cert,
    #[n(3)]
    Reward,
    #[n(4)]
    Vote,
    #[n(5)]
    Propose,
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct Redeemer {
    #[n(0)]
    pub tag: RedeemerTag,

    #[n(1)]
    pub index: u32,

    #[n(2)]
    pub data: PlutusData,

    #[n(3)]
    pub ex_units: ExUnits,
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone, PartialOrd, Ord)]
pub struct RedeemersKey {
    #[n(0)]
    pub tag: RedeemerTag,
    #[n(1)]
    pub index: u32,
}

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct RedeemersValue {
    #[n(0)]
    pub data: PlutusData,
    #[n(1)]
    pub ex_units: ExUnits,
}

#[derive(Debug, PartialEq, Clone, Serialize, Deserialize)]
pub enum Redeemers {
    List(Vec<Redeemer>),
    Map(BTreeMap<RedeemersKey, RedeemersValue>),
}

codec_by_datatype! {
    Redeemers,
    Array | ArrayIndef => List,
    Map | MapIndef => Map,
    ()
}

impl From<BTreeMap<RedeemersKey, RedeemersValue>> for Redeemers {
    fn from(value: BTreeMap<RedeemersKey, RedeemersValue>) -> Self {
        Redeemers::Map(value)
    }
}

pub use crate::alonzo::BootstrapWitness;

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Clone)]
#[cbor(map)]
pub struct WitnessSet<'b> {
    #[n(0)]
    pub vkeywitness: Option<NonEmptySet<VKeyWitness>>,

    #[n(1)]
    pub native_script: Option<NonEmptySet<KeepRaw<'b, NativeScript>>>,

    #[n(2)]
    pub bootstrap_witness: Option<NonEmptySet<BootstrapWitness>>,

    #[n(3)]
    pub plutus_v1_script: Option<NonEmptySet<PlutusScript<1>>>,

    #[b(4)]
    pub plutus_data: Option<KeepRaw<'b, NonEmptySet<KeepRaw<'b, PlutusData>>>>,

    #[n(5)]
    pub redeemer: Option<KeepRaw<'b, Redeemers>>,

    #[n(6)]
    pub plutus_v2_script: Option<NonEmptySet<PlutusScript<2>>>,

    #[n(7)]
    pub plutus_v3_script: Option<NonEmptySet<PlutusScript<3>>>,
}

#[deprecated(since = "1.0.0-alpha", note = "use `WitnessSet` instead")]
pub type MintedWitnessSet<'b> = WitnessSet<'b>;

#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Clone)]
#[cbor(map)]
pub struct PostAlonzoAuxiliaryData {
    #[n(0)]
    pub metadata: Option<Metadata>,

    #[n(1)]
    pub native_scripts: Option<Vec<NativeScript>>,

    #[n(2)]
    pub plutus_v1_scripts: Option<Vec<PlutusScript<1>>>,

    #[n(3)]
    pub plutus_v2_scripts: Option<Vec<PlutusScript<2>>>,

    #[n(4)]
    pub plutus_v3_scripts: Option<Vec<PlutusScript<3>>>,
}

pub use babbage::DatumHash;

pub use babbage::DatumOption;

#[deprecated(since = "0.31.0", note = "use `PlutusScript<1>` instead")]
pub type PlutusV1Script = PlutusScript<1>;

#[deprecated(since = "0.31.0", note = "use `PlutusScript<2>` instead")]
pub type PlutusV2Script = PlutusScript<2>;

#[deprecated(since = "0.31.0", note = "use `PlutusScript<3>` instead")]
pub type PlutusV3Script = PlutusScript<3>;

// script = [0, native_script // 1, plutus_v1_script // 2, plutus_v2_script //
// 3, plutus_v3_script]
#[derive(Encode, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
#[cbor(flat)]
pub enum ScriptRef<'b> {
    #[n(0)]
    NativeScript(#[b(0)] KeepRaw<'b, NativeScript>),
    #[n(1)]
    PlutusV1Script(#[n(0)] PlutusScript<1>),
    #[n(2)]
    PlutusV2Script(#[n(0)] PlutusScript<2>),
    #[n(3)]
    PlutusV3Script(#[n(0)] PlutusScript<3>),
}

crate::flat_enum::decode_flat_enum!(ScriptRef<'b>,
    0 => NativeScript(script),
    1 => PlutusV1Script(script),
    2 => PlutusV2Script(script),
    3 => PlutusV3Script(script),
);

#[cfg(feature = "unstable")]
crate::babbage::decode_joined_script_ref!(
    ScriptRef,
    PlutusV1Script,
    PlutusV2Script,
    PlutusV3Script
);

// TODO: Remove in favour of multierascriptref
impl<'b> From<babbage::ScriptRef<'b>> for ScriptRef<'b> {
    fn from(value: babbage::ScriptRef<'b>) -> Self {
        match value {
            babbage::ScriptRef::NativeScript(x) => Self::NativeScript(x),
            babbage::ScriptRef::PlutusV1Script(x) => Self::PlutusV1Script(x),
            babbage::ScriptRef::PlutusV2Script(x) => Self::PlutusV2Script(x),
        }
    }
}

#[deprecated(since = "1.0.0-alpha", note = "use `ScriptRef` instead")]
pub type MintedScriptRef<'b> = ScriptRef<'b>;

pub use crate::alonzo::AuxiliaryData;

/// A memory representation of an already minted block
///
/// This structure allows to retrieve the
/// original CBOR bytes for each structure that might require hashing. In this
/// way, we make sure that the resulting hash matches what exists on-chain.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Clone)]
pub struct Block<'b> {
    #[n(0)]
    pub header: KeepRaw<'b, Header>,

    #[b(1)]
    pub transaction_bodies: Vec<KeepRaw<'b, TransactionBody<'b>>>,

    #[n(2)]
    pub transaction_witness_sets: Vec<KeepRaw<'b, WitnessSet<'b>>>,

    #[n(3)]
    pub auxiliary_data_set: BTreeMap<TransactionIndex, KeepRaw<'b, AuxiliaryData>>,

    #[n(4)]
    pub invalid_transactions: Option<Vec<TransactionIndex>>,
}

#[deprecated(since = "1.0.0-alpha", note = "use `Block` instead")]
pub type MintedBlock<'b> = Block<'b>;

#[derive(Clone, Serialize, Deserialize, Encode, Decode, Debug, PartialEq)]
pub struct Tx<'b> {
    #[b(0)]
    pub transaction_body: KeepRaw<'b, TransactionBody<'b>>,

    #[n(1)]
    pub transaction_witness_set: KeepRaw<'b, WitnessSet<'b>>,

    #[n(2)]
    pub success: bool,

    #[n(3)]
    pub auxiliary_data: Nullable<KeepRaw<'b, AuxiliaryData>>,
}

impl Eq for Tx<'_> {}

#[deprecated(since = "1.0.0-alpha", note = "use `Tx` instead")]
pub type MintedTx<'b> = Tx<'b>;

#[cfg(test)]
mod tests {
    use super::{Anchor, Block, Certificate, TransactionBody};
    use pallas_codec::minicbor;

    type BlockWrapper<'b> = (u16, Block<'b>);

    #[test]
    fn anchor_url_decodes_in_either_length_form() {
        let hash = "5820".to_string() + &"11".repeat(32);
        for url in ["63616263", "7f6161626263ff"] {
            let raw = hex::decode(format!("82{url}{hash}")).unwrap();
            let anchor: Anchor = minicbor::decode(&raw).unwrap();
            assert_eq!(anchor.url, "abc", "{url}");
            assert_eq!(anchor.content_hash, crate::Hash::new([0x11; 32]), "{url}");
        }
    }

    mod unstable_build {
        use super::super::{
            Certificate, DRep, DatumOption, RationalNumber, Relay, StakeCredential,
            TransactionBody, TransactionOutput, Value, Voter,
        };
        use super::super::{Constitution, GovAction, Vote};
        use crate::flat_enum::{assert_reads_either_length_form, decode_all};
        use pallas_codec::minicbor;
        use pallas_codec::utils::CborWrap;

        const HASH: &str = "581c11111111111111111111111111111111111111111111111111111111";

        #[test]
        fn a_value_reads_either_length_form_to_its_end() {
            let multi = format!("a1{HASH}a14001");
            let definite = format!("8201{multi}");
            assert_reads_either_length_form::<Value>(std::slice::from_ref(&definite));

            let expected: Value = decode_all(&hex::decode(&definite).unwrap());
            let extra: Value = decode_all(&hex::decode(format!("8301{multi}00")).unwrap());
            assert_eq!(extra, expected);
        }

        #[test]
        fn a_value_in_an_indefinite_array_short_of_its_fields_is_refused() {
            assert!(minicbor::decode::<Value>(&hex::decode("9f01ff").unwrap()).is_err());
        }

        #[test]
        fn certificates_read_either_length_form() {
            let credential = format!("8200{HASH}");
            let drep = format!("8201{HASH}");
            let anchor = format!("826161 5820{}", "55".repeat(32)).replace(' ', "");
            let pool = format!(
                "8a03{HASH}5820{vrf}0001d81e820102581de0{account}d9010281{HASH}80{anchor}",
                vrf = "99".repeat(32),
                account = "77".repeat(28),
            );
            assert_reads_either_length_form::<Certificate>(&[
                format!("8200{credential}"),
                format!("8201{credential}"),
                format!("8302{credential}{HASH}"),
                pool,
                format!("8304{HASH}1903e8"),
                format!("8307{credential}1a001e8480"),
                format!("8308{credential}1a001e8480"),
                format!("8309{credential}{drep}"),
                format!("840a{credential}{HASH}8102"),
                format!("840b{credential}{HASH}00"),
                format!("840c{credential}{drep}00"),
                format!("850d{credential}{HASH}{drep}00"),
                format!("830e{credential}{credential}"),
                format!("830f{credential}{anchor}"),
                format!("8410{credential}1a000f4240{anchor}"),
                format!("8311{credential}1a000f4240"),
                format!("8312{credential}{anchor}"),
            ]);
            for refused in ["9f05ff", "9f13f6ff", "9f0e8200ff", "8105"] {
                assert!(
                    minicbor::decode::<Certificate>(&hex::decode(refused).unwrap()).is_err(),
                    "{refused} must be refused"
                );
            }
        }

        #[test]
        fn governance_actions_read_either_length_form() {
            use super::super::GovAction;

            let id = format!("825820{}00", "66".repeat(32));
            let credential = format!("8200{HASH}");
            let account = format!("581de0{}", "77".repeat(28));
            let anchor = format!("826161 5820{}", "55".repeat(32)).replace(' ', "");
            assert_reads_either_length_form::<GovAction>(&[
                format!("8400{id}a100182c{HASH}"),
                format!("8301{id}820a00"),
                format!("8302a1{account}01{HASH}"),
                format!("8203{id}"),
                format!("8504{id}d9010281{credential}a1{credential}01d81e820102"),
                format!("8305{id}82{anchor}{HASH}"),
                "8106".to_string(),
            ]);
            for refused in ["8107", "9f07ff"] {
                assert!(
                    minicbor::decode::<GovAction>(&hex::decode(refused).unwrap()).is_err(),
                    "{refused} must be refused"
                );
            }
            // The version of a hard fork is itself read in either length form.
            let definite: GovAction = decode_all(&hex::decode("8301f6820b01").unwrap());
            let indefinite: GovAction = decode_all(&hex::decode("9f01f69f0b01ffff").unwrap());
            assert_eq!(definite, indefinite);
            assert_eq!(definite, GovAction::HardForkInitiation(None, (11, 1)));
        }

        #[test]
        fn reference_scripts_read_either_length_form() {
            use super::super::ScriptRef;

            assert_reads_either_length_form::<ScriptRef>(&[
                "8200820500".to_string(),
                "8201434e4d01".to_string(),
                "8202434e4d01".to_string(),
                "8203434e4d01".to_string(),
            ]);
            // A native script keeps its bytes as written, whatever the pair.
            let script: ScriptRef = decode_all(&[0x9f, 0x00, 0x9f, 0x05, 0x00, 0xff, 0xff]);
            match script {
                ScriptRef::NativeScript(script) => {
                    assert_eq!(script.raw_cbor(), [0x9f, 0x05, 0x00, 0xff])
                }
                other => panic!("expected a native script, got {other:?}"),
            }
            assert!(
                minicbor::decode::<ScriptRef>(&hex::decode("9f04434e4d01ff").unwrap()).is_err()
            );
        }

        #[test]
        fn a_drep_reads_either_length_form() {
            assert_reads_either_length_form::<DRep>(&[
                format!("8200{HASH}"),
                format!("8201{HASH}"),
                "8102".to_string(),
                "8103".to_string(),
            ]);
        }

        #[test]
        fn a_voter_reads_either_length_form() {
            assert_reads_either_length_form::<Voter>(&[
                format!("8200{HASH}"),
                format!("8201{HASH}"),
                format!("8202{HASH}"),
                format!("8203{HASH}"),
                format!("8204{HASH}"),
            ]);
        }

        /// Decodes a generated transaction body that ends exactly where its bytes do.
        fn generated_body(hex: &str) -> TransactionBody<'static> {
            let bytes: &'static [u8] = Box::leak(hex::decode(hex).unwrap().into_boxed_slice());
            let mut d = minicbor::Decoder::new(bytes);
            let body = d
                .decode()
                .unwrap_or_else(|e| panic!("the body must decode: {e}"));
            assert_eq!(
                d.position(),
                bytes.len(),
                "the body must be read to its end"
            );
            body
        }

        #[test]
        fn generated_enums_in_indefinite_arrays_decode() {
            let body = generated_body(include_str!(
                "../../../test_data/dijkstra-generated/body-credential-indefinite.hex"
            ));
            assert_eq!(
                body.certificates.unwrap().to_vec(),
                vec![Certificate::StakeDelegation(
                    StakeCredential::ScriptHash(
                        "17ab434af5e4d2fcc4815897879f52d2068af2dc2630974ac0333a2b"
                            .parse()
                            .unwrap()
                    ),
                    "bc7069ba4ab9909c4b1517f3bd9ccbb45b075569c163820971dbe63e"
                        .parse()
                        .unwrap(),
                )]
            );

            let body = generated_body(include_str!(
                "../../../test_data/dijkstra-generated/body-drep-indefinite.hex"
            ));
            let dreps: Vec<_> = body
                .certificates
                .unwrap()
                .to_vec()
                .into_iter()
                .map(|certificate| match certificate {
                    Certificate::VoteRegDeleg(_, drep, _) => drep,
                    other => panic!("{other:?} is not a vote delegation"),
                })
                .collect();
            assert_eq!(dreps, vec![DRep::NoConfidence, DRep::Abstain]);

            let body = generated_body(include_str!(
                "../../../test_data/dijkstra-generated/body-datum-option-indefinite.hex"
            ));
            let datums: Vec<_> = body
                .outputs
                .iter()
                .map(|output| match output {
                    TransactionOutput::PostAlonzo(output) => output.datum_option.clone().unwrap(),
                    TransactionOutput::Legacy(_) => panic!("the outputs are in map form"),
                })
                .collect();
            assert!(matches!(
                &*datums[0],
                DatumOption::Hash(hash)
                    if hash.to_string() == "f76479ff10b1f158e4b6c98049836b3bd0abe3fcceab1a5d646fdaa8f0d312fb"
            ));
            assert!(matches!(
                &*datums[1],
                DatumOption::Data(CborWrap(data)) if data.raw_cbor() == [0x80]
            ));

            let body = generated_body(include_str!(
                "../../../test_data/dijkstra-generated/body-voter-indefinite.hex"
            ));
            let voters: Vec<_> = body.voting_procedures.unwrap().into_keys().collect();
            assert_eq!(
                voters,
                vec![Voter::ConstitutionalCommitteeKey(
                    "7ff244d677b8920e733c5117a58478eb164d06298ca4bde583ac1e76"
                        .parse()
                        .unwrap()
                )]
            );
        }

        #[test]
        fn a_relay_in_an_indefinite_array_reads_to_its_break() {
            let bytes = hex::decode(include_str!(
                "../../../test_data/dijkstra-generated/relay-indefinite.hex"
            ))
            .unwrap();
            let relay: Relay = decode_all(&bytes);
            assert_eq!(
                relay,
                Relay::MultiHostName("\u{241a}\u{3bdc1}\u{d0}".to_string())
            );
        }

        #[test]
        fn a_rational_in_an_indefinite_array_reads_to_its_break() {
            let ratio: RationalNumber = decode_all(&hex::decode("d81e9f0102ff").unwrap());
            assert_eq!(
                ratio,
                RationalNumber {
                    numerator: 1,
                    denominator: 2
                }
            );
        }

        #[test]
        fn governance_ending_in_an_absent_value_reencodes_as_the_ledger_wrote_it() {
            let bytes = hex::decode(include_str!(
                "../../../test_data/dijkstra-generated/body-governance-ending-in-null.hex"
            ))
            .unwrap();
            let body: TransactionBody = minicbor::decode(&bytes).unwrap();

            let votes = body.voting_procedures.as_ref().unwrap();
            let (_, procedures) = votes.iter().next().unwrap();
            let (id, procedure) = procedures.iter().next().unwrap();
            assert_eq!(id.action_index, 41156);
            assert_eq!(procedure.vote, Vote::Abstain);
            assert_eq!(procedure.anchor, None);

            let actions: Vec<_> = body
                .proposal_procedures
                .as_ref()
                .unwrap()
                .iter()
                .map(|proposal| &proposal.gov_action)
                .collect();
            assert!(matches!(
                actions[0],
                GovAction::NewConstitution(
                    Some(_),
                    Constitution {
                        guardrail_script: None,
                        ..
                    }
                )
            ));
            assert!(matches!(
                actions[1],
                GovAction::ParameterChange(None, _, None)
            ));
            assert!(matches!(
                actions[2],
                GovAction::TreasuryWithdrawals(_, None)
            ));
            assert!(matches!(actions[3], GovAction::NoConfidence(None)));
            assert_eq!(
                hex::encode(minicbor::to_vec(&body).unwrap()),
                hex::encode(&bytes)
            );
        }
    }

    #[cfg(test)]
    mod tests_voter {
        use super::super::Voter;
        use crate::Hash;
        use std::cmp::Ordering;
        use test_case::test_case;

        fn fake_hash(prefix: &str) -> Hash<28> {
            let null_hash: [u8; 28] = [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
            Hash::from(&[prefix.as_bytes(), &null_hash].concat()[0..28])
        }

        fn cc_script(prefix: &str) -> Voter {
            Voter::ConstitutionalCommitteeScript(fake_hash(prefix))
        }

        fn cc_key(prefix: &str) -> Voter {
            Voter::ConstitutionalCommitteeKey(fake_hash(prefix))
        }

        fn drep_script(prefix: &str) -> Voter {
            Voter::DRepScript(fake_hash(prefix))
        }

        fn drep_key(prefix: &str) -> Voter {
            Voter::DRepKey(fake_hash(prefix))
        }

        fn spo(prefix: &str) -> Voter {
            Voter::StakePoolKey(fake_hash(prefix))
        }

        #[test_case(cc_script("alice"), cc_script("alice") => Ordering::Equal)]
        #[test_case(cc_script("alice"), cc_key("alice") => Ordering::Less)]
        #[test_case(cc_script("alice"), drep_script("alice") => Ordering::Less)]
        #[test_case(cc_script("alice"), drep_key("alice") => Ordering::Less)]
        #[test_case(cc_script("alice"), spo("alice") => Ordering::Less)]
        #[test_case(cc_script("bob"), cc_script("alice") => Ordering::Greater)]
        #[test_case(drep_script("alice"), cc_script("alice") => Ordering::Greater)]
        #[test_case(drep_script("alice"), cc_key("alice") => Ordering::Greater)]
        #[test_case(drep_script("alice"), drep_script("alice") => Ordering::Equal)]
        #[test_case(drep_script("alice"), drep_key("alice") => Ordering::Less)]
        #[test_case(drep_script("alice"), spo("alice") => Ordering::Less)]
        #[test_case(drep_script("bob"), drep_script("alice") => Ordering::Greater)]
        fn voter_ordering(left: Voter, right: Voter) -> Ordering {
            left.cmp(&right)
        }
    }

    #[test]
    fn block_isomorphic_decoding_encoding() {
        let test_blocks = [
            include_str!("../../../test_data/conway1.block"),
            include_str!("../../../test_data/conway2.block"),
            // interesting block with extreme values
            include_str!("../../../test_data/conway3.block"),
            // interesting block with extreme values
            include_str!("../../../test_data/conway4.block"),
            // mainnet block at protocol version 11
            include_str!("../../../test_data/conway-v11.block"),
            // peculiar block with hash-size issue
            #[cfg(feature = "relaxed")]
            include_str!("../../../test_data/conway8.block"),
        ];

        for (idx, block_str) in test_blocks.iter().enumerate() {
            println!("decoding test block {}", idx + 1);
            let bytes = hex::decode(block_str).unwrap_or_else(|_| panic!("bad block file {idx}"));

            let block: BlockWrapper = minicbor::decode(&bytes)
                .unwrap_or_else(|e| panic!("error decoding cbor for file {idx}: {e:?}"));

            let bytes2 = minicbor::to_vec(block)
                .unwrap_or_else(|e| panic!("error encoding block cbor for file {idx}: {e:?}"));

            assert!(bytes.eq(&bytes2), "re-encoded bytes didn't match original");
        }
    }

    #[test]
    fn certificates_ending_in_an_absent_value_reencode_as_the_ledger_wrote_them() {
        let bytes = hex::decode(include_str!(
            "../../../test_data/dijkstra-generated/body-certificates-ending-in-null.hex"
        ))
        .unwrap();
        let body: TransactionBody = minicbor::decode(&bytes).unwrap();

        let certificates = body.certificates.as_ref().unwrap();
        assert!(matches!(
            certificates[0],
            Certificate::PoolRegistration {
                pool_metadata: None,
                ..
            }
        ));
        assert!(matches!(
            certificates[1],
            Certificate::ResignCommitteeCold(_, None)
        ));
        assert!(matches!(
            certificates[2],
            Certificate::RegDRepCert(_, 12887877104563797838, None)
        ));
        assert!(matches!(
            certificates[3],
            Certificate::UpdateDRepCert(_, None)
        ));
        assert_eq!(
            hex::encode(minicbor::to_vec(&body).unwrap()),
            hex::encode(&bytes)
        );
    }

    #[test]
    fn cost_models_of_the_three_named_languages_round_trip() {
        // a map of three, keys 0, 1 and 2
        let wire = hex::decode("a30082010201810302822004").expect("hex");

        let models: super::CostModels = minicbor::decode(&wire).expect("decode");
        assert!(models.unknown.is_empty());

        assert_eq!(
            hex::encode(minicbor::to_vec(&models).expect("encode")),
            hex::encode(&wire)
        );
    }

    #[test]
    fn cost_models_beyond_the_named_languages_round_trip() {
        // a map of five, keys 0, 1, 2, 3 and 9
        let wire = hex::decode("a5008201020181030282200403810509820607").expect("hex");

        let models: super::CostModels = minicbor::decode(&wire).expect("decode");
        let carried: Vec<u64> = models.unknown.keys().copied().collect();
        assert_eq!(carried, vec![3, 9]);

        assert_eq!(
            hex::encode(minicbor::to_vec(&models).expect("encode")),
            hex::encode(&wire)
        );
    }

    #[test_case::test_case("a0" ; "no language")]
    #[test_case::test_case("a1008101" ; "plutus v1 only")]
    #[test_case::test_case("a1028101" ; "plutus v3 only")]
    #[test_case::test_case("a2018101028102" ; "plutus v2 and v3")]
    #[test_case::test_case("a1038105" ; "one later language only")]
    #[test_case::test_case("a1009818000000000000000000000000000000000000000000000000" ; "plutus v1 with 24 values")]
    #[test_case::test_case("a1039818000000000000000000000000000000000000000000000000" ; "one later language with 24 values")]
    fn cost_models_missing_a_named_language_round_trip(wire: &str) {
        let models: super::CostModels = minicbor::decode(&hex::decode(wire).unwrap()).unwrap();

        assert_eq!(hex::encode(minicbor::to_vec(&models).unwrap()), wire);
    }

    /// The cost models entry of a node's `GetCurrentPParams` reply on the
    /// rc-2026w49 Leios testnet, which is its sixteenth field.
    fn node_cost_models() -> &'static [u8] {
        const REPLY: &[u8] = include_bytes!(
            "../../../test_data/leios-rc-2026w49-local-state-query/get-current-pparams.cbor"
        );

        let mut d = minicbor::Decoder::new(REPLY);
        d.array().expect("the pparams are an array");
        for _ in 0..15 {
            d.skip().expect("a field before the cost models");
        }
        let start = d.position();
        d.skip().expect("the cost models");
        &REPLY[start..d.position()]
    }

    #[test]
    fn the_node_cost_models_read_back_as_cardano_cli_reports_them() {
        let printed: serde_json::Value = serde_json::from_str(include_str!(
            "../../../test_data/leios-rc-2026w49-local-state-query/protocol-parameters.json"
        ))
        .expect("JSON");
        let cardano_cli: std::collections::BTreeMap<String, Vec<i64>> =
            serde_json::from_value(printed["costModels"].clone()).expect("cost models by language");

        let models: super::CostModels = minicbor::decode(node_cost_models()).expect("decode");
        let written = minicbor::to_vec(&models).expect("encode");
        let read_back: super::CostModels =
            minicbor::decode(&written).expect("decode the written bytes");

        let mut by_name = std::collections::BTreeMap::new();
        for (name, model) in [
            ("PlutusV1", read_back.plutus_v1),
            ("PlutusV2", read_back.plutus_v2),
            ("PlutusV3", read_back.plutus_v3),
        ] {
            if let Some(model) = model {
                by_name.insert(name.to_string(), model);
            }
        }
        for (key, model) in read_back.unknown {
            let name = match key {
                3 => "PlutusV4".to_string(),
                key => format!("language {key}"),
            };
            by_name.insert(name, model);
        }

        assert_eq!(by_name, cardano_cli);
    }

    // #[test]
    // fn fragments_decoding() {
    //     // peculiar array of outputs used in an hydra transaction
    //     let bytes = hex::decode(hex).unwrap();
    //     let outputs =
    // Vec::<TransactionOutput>::decode_fragment(&bytes).unwrap();
    //
    //     dbg!(outputs);
    //
    //     // add any loose fragment tests here
    // }
}
