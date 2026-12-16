//! Replies of the local state query in the Dijkstra era.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use pallas_codec::minicbor::{self, Decode, Decoder, Encode, Encoder, data::Type, decode, encode};
use pallas_codec::utils::{Bytes, CborWrap, KeyValuePairs, Nullable, decode_array};

use super::codec::{DEFINITE_LENGTH_LIMIT, encode_cost_model};
use super::{Addrs, BlockQuery, Client, ClientError, LedgerQuery, Request, TxIns};
pub use super::{
    Coin, CostModel, DRepVotingThresholds, DatumOption, ExUnitPrices, ExUnits,
    LegacyTransactionOutput, PoolVotingThresholds, PositiveInterval, ProtocolVersion,
    RationalNumber, UTxO, UnitInterval, Value,
};
use crate::miniprotocols::localtxsubmission::SMaybe;
use crate::miniprotocols::localtxsubmission::native_script::impl_native_script;
pub use crate::miniprotocols::localtxsubmission::primitives::{
    AddrKeyhash, PlutusScript, StakeCredential,
};

/// Protocol parameters of the Dijkstra era, one field per entry of the ledger's `eraPParams` in its order.
#[derive(Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct ProtocolParam {
    #[n(0)]
    pub minfee_a: u64,
    #[n(1)]
    pub minfee_b: u64,
    #[n(2)]
    pub max_block_body_size: u32,
    #[n(3)]
    pub max_transaction_size: u32,
    #[n(4)]
    pub max_block_header_size: u16,
    #[n(5)]
    pub key_deposit: Coin,
    #[n(6)]
    pub pool_deposit: Coin,
    #[n(7)]
    pub maximum_epoch: u32,
    #[n(8)]
    pub desired_number_of_stake_pools: u16,
    #[n(9)]
    pub pool_pledge_influence: RationalNumber,
    #[n(10)]
    pub expansion_rate: UnitInterval,
    #[n(11)]
    pub treasury_growth_rate: UnitInterval,
    #[n(12)]
    pub protocol_version: ProtocolVersion,
    #[n(13)]
    pub min_pool_cost: Coin,
    #[n(14)]
    pub ada_per_utxo_byte: Coin,
    #[n(15)]
    pub cost_models_for_script_languages: CostModels,
    #[n(16)]
    pub execution_costs: ExUnitPrices,
    #[n(17)]
    pub max_tx_ex_units: ExUnits,
    #[n(18)]
    pub max_block_ex_units: ExUnits,
    #[n(19)]
    pub max_value_size: u32,
    #[n(20)]
    pub collateral_percentage: u16,
    #[n(21)]
    pub max_collateral_inputs: u16,
    #[n(22)]
    pub pool_voting_thresholds: PoolVotingThresholds,
    #[n(23)]
    pub drep_voting_thresholds: DRepVotingThresholds,
    #[n(24)]
    pub min_committee_size: u16,
    #[n(25)]
    pub committee_term_limit: u32,
    #[n(26)]
    pub governance_action_validity_period: u32,
    #[n(27)]
    pub governance_action_deposit: Coin,
    #[n(28)]
    pub drep_deposit: Coin,
    #[n(29)]
    pub drep_inactivity_period: u32,
    #[n(30)]
    pub minfee_refscript_cost_per_byte: RationalNumber,
    #[n(31)]
    pub max_ref_script_size_per_block: u32,
    #[n(32)]
    pub max_ref_script_size_per_tx: u32,
    #[n(33)]
    pub ref_script_cost_stride: NonZeroU32,
    #[n(34)]
    pub ref_script_cost_multiplier: PositiveInterval,
    #[n(35)]
    pub max_pledge_leverage: Nullable<RationalNumber>,
    #[n(36)]
    pub min_pool_margin: UnitInterval,
    #[n(37)]
    pub leios_announcement_period_length: u32,
    #[n(38)]
    pub leios_vote_period_length: u32,
    #[n(39)]
    pub leios_diffusion_period_length: u32,
    #[n(40)]
    pub leios_committee_size: u16,
    #[n(41)]
    pub leios_quorum_stake_threshold: UnitInterval,
    #[n(42)]
    pub max_endorser_block_references_size: u32,
    #[n(43)]
    pub max_endorser_block_txs_size: u32,
    #[n(44)]
    pub max_endorser_block_execution_units: ExUnits,
    #[n(45)]
    pub max_ref_script_size_per_endorser_block: u32,
    #[n(46)]
    pub peras_min_candidate_block_age: u32,
    #[n(47)]
    pub peras_healing_factor: PositiveInterval,
    #[n(48)]
    pub peras_cert_boost: u16,
    #[n(49)]
    pub peras_target_committee_size: u16,
    #[n(50)]
    pub peras_bootstrap_round: SMaybe<u32>,
    #[n(51)]
    pub peras_quorum_threshold_safety_margin: UnitInterval,
    #[n(52)]
    pub ref_inputs_cost_per_multi_asset_byte: Coin,
    #[n(53)]
    pub ref_inputs_cost_per_datum_byte: Coin,
}

/// Cost models of the Dijkstra era, with key 3 for Plutus V4.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct CostModels {
    pub plutus_v1: Option<CostModel>,

    pub plutus_v2: Option<CostModel>,

    pub plutus_v3: Option<CostModel>,

    pub plutus_v4: Option<CostModel>,

    pub unknown: BTreeMap<u64, CostModel>,
}

impl CostModels {
    /// Every model with its key, ascending.
    fn entries(&self) -> BTreeMap<u64, &CostModel> {
        let mut entries: BTreeMap<u64, &CostModel> = self
            .unknown
            .iter()
            .map(|(key, model)| (*key, model))
            .collect();

        let named = [
            (0u64, &self.plutus_v1),
            (1, &self.plutus_v2),
            (2, &self.plutus_v3),
            (3, &self.plutus_v4),
        ];

        for (key, model) in named {
            if let Some(model) = model {
                entries.insert(key, model);
            }
        }

        entries
    }
}

impl<'b, C> Decode<'b, C> for CostModels {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        let mut unknown: BTreeMap<u64, CostModel> = d.decode_with(ctx)?;

        Ok(Self {
            plutus_v1: unknown.remove(&0),
            plutus_v2: unknown.remove(&1),
            plutus_v3: unknown.remove(&2),
            plutus_v4: unknown.remove(&3),
            unknown,
        })
    }
}

impl<C> Encode<C> for CostModels {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        let entries = self.entries();
        let definite = entries.len() <= DEFINITE_LENGTH_LIMIT;

        if definite {
            e.map(entries.len() as u64)?;
        } else {
            e.begin_map()?;
        }

        for (key, model) in entries {
            e.u64(key)?;
            encode_cost_model(e, model)?;
        }

        if !definite {
            e.end()?;
        }

        Ok(())
    }
}

/// Get the current protocol parameters of the Dijkstra era.
pub async fn get_current_pparams(
    client: &mut Client,
    era: u16,
) -> Result<ProtocolParam, ClientError> {
    let query = BlockQuery::GetCurrentPParams;
    let query = LedgerQuery::BlockQuery(era, query);
    let query = Request::LedgerQuery(query);
    let (result,) = client.query(query).await?;

    Ok(result)
}

/// Get the UTxO of the Dijkstra era held at the given addresses.
pub async fn get_utxo_by_address(
    client: &mut Client,
    era: u16,
    val: Addrs,
) -> Result<UTxOByAddress, ClientError> {
    let query = BlockQuery::GetUTxOByAddress(val);
    let query = LedgerQuery::BlockQuery(era, query);
    let query = Request::LedgerQuery(query);
    let (result,) = client.query(query).await?;

    Ok(result)
}

/// Get the UTxO of the Dijkstra era at the given transaction inputs.
pub async fn get_utxo_by_txin(
    client: &mut Client,
    era: u16,
    val: TxIns,
) -> Result<UTxOByTxin, ClientError> {
    let query = BlockQuery::GetUTxOByTxIn(val);
    let query = LedgerQuery::BlockQuery(era, query);
    let query = Request::LedgerQuery(query);
    let (result,) = client.query(query).await?;

    Ok(result)
}

/// Get the whole UTxO of the Dijkstra era.
pub async fn get_utxo_whole(client: &mut Client, era: u16) -> Result<UTxOWhole, ClientError> {
    let query = BlockQuery::GetUTxOWhole;
    let query = LedgerQuery::BlockQuery(era, query);
    let query = Request::LedgerQuery(query);
    let (result,) = client.query(query).await?;

    Ok(result)
}

pub type UTxOByAddress = KeyValuePairs<UTxO, TransactionOutput>;

pub type UTxOByTxin = UTxOByAddress;

pub type UTxOWhole = UTxOByAddress;

/// Transaction output of a Dijkstra UTxO reply, in its map or array form.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum TransactionOutput {
    Current(PostAlonsoTransactionOutput),
    Legacy(LegacyTransactionOutput),
}

/// Map form of a Dijkstra transaction output.
#[derive(Debug, Encode, Decode, PartialEq, Eq, Clone)]
#[cbor(map)]
pub struct PostAlonsoTransactionOutput {
    #[n(0)]
    pub address: Bytes,

    #[n(1)]
    pub amount: Value,

    #[n(2)]
    pub inline_datum: Option<DatumOption>,

    #[n(3)]
    pub script_ref: Option<CborWrap<ScriptRef>>,
}

/// Script a Dijkstra output holds as its reference script.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum ScriptRef {
    NativeScript(NativeScript),
    PlutusV1Script(PlutusScript<1>),
    PlutusV2Script(PlutusScript<2>),
    PlutusV3Script(PlutusScript<3>),
    PlutusV4Script(PlutusScript<4>),
}

/// Native script of the Dijkstra era, the Shelley scripts and a guard credential.
///
/// Encoding writes every array with a definite length, whatever length the decoded bytes used.
#[derive(Debug)]
pub enum NativeScript {
    ScriptPubkey(AddrKeyhash),
    ScriptAll(Vec<NativeScript>),
    ScriptAny(Vec<NativeScript>),
    ScriptNOfK(i64, Vec<NativeScript>),
    InvalidBefore(u64),
    InvalidHereafter(u64),
    ScriptRequireGuard(StakeCredential),
}

impl_native_script!(NativeScript { 6 => ScriptRequireGuard(decode_guard) });

/// Decodes the credential of a guard script, written as an array of either length form.
fn decode_guard<C>(d: &mut Decoder<'_>, ctx: &mut C) -> Result<StakeCredential, decode::Error> {
    decode_array(d, |a| match a.decode_with(ctx)? {
        0i64 => Ok(StakeCredential::AddrKeyhash(a.decode_with(ctx)?)),
        1 => Ok(StakeCredential::ScriptHash(a.decode_with(ctx)?)),
        variant => Err(decode::Error::unknown_variant(variant)),
    })
}

impl<'b, C> Decode<'b, C> for TransactionOutput {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        match d.datatype()? {
            Type::Map | Type::MapIndef => Ok(Self::Current(d.decode_with(ctx)?)),
            Type::Array | Type::ArrayIndef => Ok(Self::Legacy(d.decode_with(ctx)?)),
            _ => Err(decode::Error::message(
                "unknown cbor data type for TransactionOutput enum",
            )),
        }
    }
}

impl<C> Encode<C> for TransactionOutput {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::Current(x) => e.encode_with(x, ctx)?,
            Self::Legacy(x) => e.encode_with(x, ctx)?,
        };

        Ok(())
    }
}

impl<'b, C> Decode<'b, C> for ScriptRef {
    fn decode(d: &mut Decoder<'b>, ctx: &mut C) -> Result<Self, decode::Error> {
        d.array()?;

        match d.u8()? {
            0 => Ok(Self::NativeScript(d.decode_with(ctx)?)),
            1 => Ok(Self::PlutusV1Script(d.decode_with(ctx)?)),
            2 => Ok(Self::PlutusV2Script(d.decode_with(ctx)?)),
            3 => Ok(Self::PlutusV3Script(d.decode_with(ctx)?)),
            4 => Ok(Self::PlutusV4Script(d.decode_with(ctx)?)),
            x => Err(decode::Error::message(format!(
                "invalid variant for script enum: {x}"
            ))),
        }
    }
}

impl<C> Encode<C> for ScriptRef {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), encode::Error<W::Error>> {
        match self {
            Self::NativeScript(x) => e.encode_with((0, x), ctx)?,
            Self::PlutusV1Script(x) => e.encode_with((1, x), ctx)?,
            Self::PlutusV2Script(x) => e.encode_with((2, x), ctx)?,
            Self::PlutusV3Script(x) => e.encode_with((3, x), ctx)?,
            Self::PlutusV4Script(x) => e.encode_with((4, x), ctx)?,
        };

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::UTxOByAddress;
    use pallas_codec::minicbor;

    const COIN: &str = "011a000f4240";

    fn reply(output: &str) -> Vec<u8> {
        let input = format!("825820{}01", "00".repeat(32));
        hex::decode(format!("a1{input}{output}")).unwrap()
    }

    fn address() -> String {
        format!("00581d61{}", "00".repeat(28))
    }

    fn output_with_script_ref(script_ref: &str) -> String {
        let len = script_ref.len() / 2;
        let header = if len < 24 {
            format!("{:02x}", 0x40 + len)
        } else {
            format!("58{len:02x}")
        };
        format!("a3{}{COIN}03d818{header}{script_ref}", address())
    }

    fn reads_and_reencodes(bytes: &[u8]) -> String {
        let reply: UTxOByAddress = minicbor::decode(bytes).unwrap();
        assert_eq!(
            hex::encode(minicbor::to_vec(&reply).unwrap()),
            hex::encode(bytes)
        );
        format!("{reply:?}")
    }

    fn refusal(bytes: &[u8]) -> String {
        minicbor::decode::<UTxOByAddress>(bytes)
            .expect_err("the reply is refused")
            .to_string()
    }

    #[test]
    fn a_reply_with_every_output_key_reads_and_reencodes() {
        let output = format!(
            "a4{}{COIN}0282005820{}03d81849820346450101002499",
            address(),
            "11".repeat(32)
        );

        let debug = reads_and_reencodes(&reply(&output));

        assert!(debug.contains("Hash("), "{debug}");
        assert!(debug.contains("PlutusV3Script"), "{debug}");
    }

    #[test]
    fn a_reply_with_only_the_required_output_keys_reads_and_reencodes() {
        reads_and_reencodes(&reply(&format!("a2{}{COIN}", address())));
    }

    #[test]
    fn a_reply_with_an_array_output_reads_and_reencodes() {
        let output = format!(
            "83581d61{}1a000f42405820{}",
            "00".repeat(28),
            "22".repeat(32)
        );

        let debug = reads_and_reencodes(&reply(&output));

        assert!(debug.contains("Legacy("), "{debug}");
    }

    #[test]
    fn a_reply_missing_the_output_amount_is_refused() {
        let error = refusal(&reply(&format!("a1{}", address())));

        assert!(error.contains("missing value"), "{error}");
    }

    #[test]
    fn a_reply_with_every_shelley_native_script_reads_and_reencodes() {
        let native = format!(
            "8201848200581c{}82028083030181820405820509",
            "00".repeat(28)
        );

        let debug = reads_and_reencodes(&reply(&output_with_script_ref(&format!("8200{native}"))));

        for variant in [
            "ScriptAll",
            "ScriptPubkey",
            "ScriptAny",
            "ScriptNOfK",
            "InvalidBefore",
            "InvalidHereafter",
        ] {
            assert!(debug.contains(variant), "{variant} in {debug}");
        }
    }

    #[test]
    fn a_reply_with_a_guard_native_script_reads_and_reencodes() {
        for (credential, read_as) in [
            (
                format!("8200581c{}", "00".repeat(28)),
                "ScriptRequireGuard(AddrKeyhash(",
            ),
            (
                format!("8201581c{}", "11".repeat(28)),
                "ScriptRequireGuard(ScriptHash(",
            ),
        ] {
            let script_ref = format!("82008206{credential}");

            let debug = reads_and_reencodes(&reply(&output_with_script_ref(&script_ref)));

            assert!(debug.contains(read_as), "{debug}");
        }
    }

    /// Reads `script` alone, to its last byte, and as the reference script of a reply's output.
    fn read_alone_and_in_a_reply(script: &str) -> super::NativeScript {
        let bytes = hex::decode(script).unwrap();
        let mut d = minicbor::Decoder::new(&bytes);
        let alone: super::NativeScript = d.decode().unwrap();
        assert_eq!(d.position(), bytes.len(), "{script}");

        let reply = reply(&output_with_script_ref(&format!("8200{script}")));
        let reply: UTxOByAddress = minicbor::decode(&reply).unwrap();
        let super::TransactionOutput::Current(output) = &reply[0].1 else {
            panic!("expected a map output");
        };
        let Some(super::ScriptRef::NativeScript(held)) = output.script_ref.as_deref() else {
            panic!("expected a native script");
        };
        assert_eq!(*held, alone, "{script}");

        alone
    }

    #[test]
    fn native_script_arrays_of_either_length_form_read_as_the_same_script() {
        use super::NativeScript::*;
        use super::StakeCredential::{AddrKeyhash, ScriptHash};

        let slots = || vec![InvalidBefore(0), InvalidHereafter(0)];
        let key = "581c".to_string() + &"07".repeat(28);
        let guards = || {
            vec![
                ScriptRequireGuard(AddrKeyhash([7; 28].into())),
                ScriptRequireGuard(ScriptHash([7; 28].into())),
                InvalidHereafter(0),
            ]
        };

        for (script, expected) in [
            ("82019f9f0400ff820500ff".into(), ScriptAll(slots())),
            ("8201829f0400ff820500".into(), ScriptAll(slots())),
            ("8202829f0400ff820500".into(), ScriptAny(slots())),
            ("830301829f0400ff820500".into(), ScriptNOfK(1, slots())),
            ("9f01829f0400ff9f0500ffff".into(), ScriptAll(slots())),
            ("9f029f9f0400ff9f0500ffffff".into(), ScriptAny(slots())),
            (
                "9f03019f9f0400ff9f0500ffffff".into(),
                ScriptNOfK(1, slots()),
            ),
            (
                format!("8201829f00{key}ff820500"),
                ScriptAll(vec![ScriptPubkey([7; 28].into()), InvalidHereafter(0)]),
            ),
            (
                format!("82069f00{key}ff"),
                ScriptRequireGuard(AddrKeyhash([7; 28].into())),
            ),
            (
                format!("82018382068200{key}82068201{key}820500"),
                ScriptAll(guards()),
            ),
            (
                format!("82018382069f00{key}ff82069f01{key}ff820500"),
                ScriptAll(guards()),
            ),
            (
                format!("8201839f068200{key}ff9f069f01{key}ffff820500"),
                ScriptAll(guards()),
            ),
        ] {
            assert_eq!(read_alone_and_in_a_reply(&script), expected, "{script}");
        }
    }

    #[test]
    fn a_native_script_is_written_with_definite_lengths() {
        let key = "581c".to_string() + &"07".repeat(28);
        let script = read_alone_and_in_a_reply(&format!("9f019f9f069f01{key}ffff9f0500ffffff"));

        assert_eq!(
            hex::encode(minicbor::to_vec(&script).unwrap()),
            format!("82018282068201{key}820500")
        );
    }

    /// The ledger refuses a script with elements past its fields. They are skipped here, as in `pallas-primitives`.
    #[test]
    fn elements_past_the_fields_of_a_native_script_are_skipped() {
        use super::NativeScript::*;

        let key = "581c".to_string() + &"07".repeat(28);
        let guard = || ScriptRequireGuard(super::StakeCredential::AddrKeyhash([7; 28].into()));

        for (script, first) in [
            ("8201829f040000ff820500".into(), InvalidBefore(0)),
            ("82018283040000820500".into(), InvalidBefore(0)),
            ("82018284030080820400820500".into(), ScriptNOfK(0, vec![])),
            (format!("82018283068200{key}00820500"), guard()),
            (format!("82018282069f00{key}00ff820500"), guard()),
            (format!("82018282068300{key}00820500"), guard()),
            (format!("8201829f068200{key}00ff820500"), guard()),
        ] {
            assert_eq!(
                read_alone_and_in_a_reply(&script),
                ScriptAll(vec![first, InvalidHereafter(0)]),
                "{script}"
            );
        }
    }

    #[test]
    fn a_native_script_short_of_a_field_or_break_is_refused() {
        let key = "581c".to_string() + &"07".repeat(28);

        for script in [
            "9f04ff".into(),
            "9f0400".into(),
            "82069fff".into(),
            "82069f00ff".into(),
            "82068100".into(),
            format!("82068100{key}"),
            format!("82069f00{key}"),
            format!("82069f02{key}ff"),
            format!("82068202{key}"),
        ] {
            let bytes = hex::decode(&script).unwrap();
            assert!(
                minicbor::decode::<super::NativeScript>(&bytes).is_err(),
                "{script}"
            );
        }
    }

    #[test]
    fn a_reply_with_a_native_script_variant_no_era_defines_is_refused() {
        let error = refusal(&reply(&output_with_script_ref("8200820700")));

        assert!(
            error.contains("unknown variant id for native script"),
            "{error}"
        );
    }

    #[test]
    fn each_plutus_script_tag_reads_as_its_language_and_reencodes() {
        use super::{PlutusScript, ScriptRef};

        fn program<const VERSION: usize>() -> PlutusScript<VERSION> {
            PlutusScript(hex::decode("450101002499").unwrap().into())
        }

        for (bytes, expected) in [
            ("820146450101002499", ScriptRef::PlutusV1Script(program())),
            ("820246450101002499", ScriptRef::PlutusV2Script(program())),
            ("820346450101002499", ScriptRef::PlutusV3Script(program())),
            ("820446450101002499", ScriptRef::PlutusV4Script(program())),
        ] {
            let script: ScriptRef = minicbor::decode(&hex::decode(bytes).unwrap()).unwrap();

            assert_eq!(script, expected, "{bytes}");
            assert_eq!(hex::encode(minicbor::to_vec(&script).unwrap()), bytes);
        }
    }

    #[test]
    fn a_reply_with_a_script_tag_no_era_defines_is_refused() {
        let error = refusal(&reply(&output_with_script_ref("820546450101002499")));

        assert!(
            error.contains("invalid variant for script enum: 5"),
            "{error}"
        );
    }

    /// The node's reply to `GetUTxOByAddress` for one address of the rc-2026w49 testnet, without the one element array the node writes around it.
    const UTXO_REPLY: &[u8] = include_bytes!(
        "../../../../../test_data/leios-rc-2026w49-local-state-query/get-utxo-by-address.cbor"
    );

    async fn connect() -> (
        crate::miniprotocols::localstate::Client,
        crate::miniprotocols::localstate::Server,
        [crate::multiplexer::RunningPlexer; 2],
    ) {
        use crate::miniprotocols::PROTOCOL_N2C_STATE_QUERY;
        use crate::miniprotocols::localstate::{Client, Server};
        use crate::multiplexer::{Bearer, Plexer};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, server) =
            tokio::join!(Bearer::connect_tcp(addr), Bearer::accept_tcp(&listener));
        let mut client = Plexer::new(client.unwrap());
        let mut server = Plexer::new(server.unwrap().0);
        let client_channel = client.subscribe_client(PROTOCOL_N2C_STATE_QUERY);
        let server_channel = server.subscribe_server(PROTOCOL_N2C_STATE_QUERY);

        (
            Client::new(client_channel),
            Server::new(server_channel),
            [client.spawn(), server.spawn()],
        )
    }

    #[tokio::test]
    async fn each_utxo_query_reads_the_node_reply() {
        use super::super::{Addr, BlockQuery, LedgerQuery, Request, TransactionInput};
        use crate::miniprotocols::localstate::ClientQueryRequest;
        use pallas_codec::utils::AnyCbor;

        let address: Addr = hex::decode("000c55c637903e6d677f647c33114afe85f17641ae4e12b62f2a150e43ec1836e53dcb0fa7d7d01c9e04743ae0ec2b376cbbe75602846b36f2")
            .unwrap()
            .into();
        let txin = TransactionInput {
            transaction_id: [0x07; 32].into(),
            index: 0,
        };
        let (mut client, mut server, _plexers) = connect().await;

        let (replies, requests) = tokio::join!(
            async {
                client.acquire(None).await.unwrap();
                [
                    super::get_utxo_by_address(&mut client, 7, vec![address.clone()]).await,
                    super::get_utxo_by_txin(&mut client, 7, [txin.clone()].into()).await,
                    super::get_utxo_whole(&mut client, 7).await,
                ]
            },
            async {
                server.recv_while_idle().await.unwrap();
                server.send_acquired().await.unwrap();
                let mut requests = Vec::new();
                for _ in 0..3 {
                    let ClientQueryRequest::Query(query) =
                        server.recv_while_acquired().await.unwrap()
                    else {
                        panic!("the client sends a query");
                    };
                    requests.push(query.into_decode::<Request>().unwrap());
                    let result = (AnyCbor::from_raw_bytes(UTXO_REPLY.to_vec()),);
                    server
                        .send_result(AnyCbor::from_encode(result))
                        .await
                        .unwrap();
                }
                requests
            },
        );

        assert_eq!(
            requests,
            [
                BlockQuery::GetUTxOByAddress(vec![address]),
                BlockQuery::GetUTxOByTxIn([txin].into()),
                BlockQuery::GetUTxOWhole,
            ]
            .map(|query| Request::LedgerQuery(LedgerQuery::BlockQuery(7, query)))
        );
        for reply in replies {
            let reply = reply.expect("the reply reads");
            assert_eq!(
                hex::encode(minicbor::to_vec(&reply).unwrap()),
                hex::encode(UTXO_REPLY)
            );
        }
    }

    /// The node's reply to `GetCurrentPParams` at epoch 39 of the rc-2026w49 testnet.
    const PPARAMS_REPLY: &[u8] = include_bytes!(
        "../../../../../test_data/leios-rc-2026w49-local-state-query/get-current-pparams.cbor"
    );

    /// What `cardano-cli dijkstra query protocol-parameters` printed for the same epoch.
    const PPARAMS_CLI: &str = include_str!(
        "../../../../../test_data/leios-rc-2026w49-local-state-query/protocol-parameters.json"
    );

    /// The members of one JSON object, with the names a comparison has read.
    struct Members {
        members: serde_json::Map<String, serde_json::Value>,
        read: std::collections::BTreeSet<String>,
    }

    impl Members {
        fn new(value: &serde_json::Value) -> Self {
            Self {
                members: value.as_object().expect("a JSON object").clone(),
                read: Default::default(),
            }
        }

        fn get(&mut self, name: &str) -> serde_json::Value {
            self.read.insert(name.to_string());
            self.members
                .get(name)
                .unwrap_or_else(|| panic!("cardano-cli writes no {name}"))
                .clone()
        }

        fn int(&mut self, name: &str, value: u64) {
            assert_eq!(self.get(name).as_u64(), Some(value), "{name}");
        }

        fn ratio(&mut self, name: &str, value: &super::RationalNumber) {
            let json = self.get(name);
            assert_ratio(name, &json, value);
        }

        fn units(&mut self, name: &str, value: &super::ExUnits) {
            let mut units = Members::new(&self.get(name));
            units.int("memory", value.mem);
            units.int("steps", value.steps);
            units.all_read(name);
        }

        fn all_read(&self, name: &str) {
            let names: std::collections::BTreeSet<String> = self.members.keys().cloned().collect();
            assert_eq!(names, self.read, "members of {name} left unread");
        }
    }

    /// A ratio equals a JSON number when the double nearest it is that number.
    fn assert_ratio(name: &str, json: &serde_json::Value, value: &super::RationalNumber) {
        let exact = 1u64 << 53;
        assert!(
            value.numerator < exact && value.denominator < exact,
            "{name} is not exact as a double"
        );
        let ratio = value.numerator as f64 / value.denominator as f64;
        assert_eq!(Some(ratio), json.as_f64(), "{name}");
    }

    #[test]
    fn the_node_pparams_reply_reencodes_as_it_came() {
        let params: super::ProtocolParam = minicbor::decode(PPARAMS_REPLY).expect("decode");

        let written = minicbor::to_vec(&params).expect("encode");

        assert_eq!(hex::encode(written), hex::encode(PPARAMS_REPLY));
    }

    #[test]
    fn the_node_pparams_reply_reads_as_cardano_cli_reports_it() {
        use pallas_codec::utils::Nullable;

        use crate::miniprotocols::localtxsubmission::SMaybe;

        let params: super::ProtocolParam = minicbor::decode(PPARAMS_REPLY).expect("decode");
        let mut node = Members::new(&serde_json::from_str(PPARAMS_CLI).expect("JSON"));

        node.int("txFeePerByte", params.minfee_a);
        node.int("txFeeFixed", params.minfee_b);
        node.int("maxBlockBodySize", params.max_block_body_size.into());
        node.int("maxTxSize", params.max_transaction_size.into());
        node.int("maxBlockHeaderSize", params.max_block_header_size.into());
        node.int("stakeAddressDeposit", (&params.key_deposit).into());
        node.int("stakePoolDeposit", (&params.pool_deposit).into());
        node.int("poolRetireMaxEpoch", params.maximum_epoch.into());
        node.int(
            "stakePoolTargetNum",
            params.desired_number_of_stake_pools.into(),
        );
        node.ratio("poolPledgeInfluence", &params.pool_pledge_influence);
        node.ratio("monetaryExpansion", &params.expansion_rate);
        node.ratio("treasuryCut", &params.treasury_growth_rate);

        let mut version = Members::new(&node.get("protocolVersion"));
        version.int("major", params.protocol_version.0);
        version.int("minor", params.protocol_version.1);
        version.all_read("protocolVersion");

        node.int("minPoolCost", (&params.min_pool_cost).into());
        node.int("utxoCostPerByte", (&params.ada_per_utxo_byte).into());

        let models = &params.cost_models_for_script_languages;
        let mut languages = Members::new(&node.get("costModels"));
        for (language, model) in [
            ("PlutusV1", &models.plutus_v1),
            ("PlutusV2", &models.plutus_v2),
            ("PlutusV3", &models.plutus_v3),
            ("PlutusV4", &models.plutus_v4),
        ] {
            let json: Vec<i64> = serde_json::from_value(languages.get(language)).expect(language);
            assert_eq!(Some(&json), model.as_ref(), "{language}");
        }
        languages.all_read("costModels");
        assert!(models.unknown.is_empty(), "{:?}", models.unknown.keys());

        let mut prices = Members::new(&node.get("executionUnitPrices"));
        prices.ratio("priceMemory", &params.execution_costs.mem_price);
        prices.ratio("priceSteps", &params.execution_costs.step_price);
        prices.all_read("executionUnitPrices");

        node.units("maxTxExecutionUnits", &params.max_tx_ex_units);
        node.units("maxBlockExecutionUnits", &params.max_block_ex_units);
        node.int("maxValueSize", params.max_value_size.into());
        node.int("collateralPercentage", params.collateral_percentage.into());
        node.int("maxCollateralInputs", params.max_collateral_inputs.into());

        let pool = &params.pool_voting_thresholds;
        let mut thresholds = Members::new(&node.get("poolVotingThresholds"));
        thresholds.ratio("motionNoConfidence", &pool.motion_no_confidence);
        thresholds.ratio("committeeNormal", &pool.committee_normal);
        thresholds.ratio("committeeNoConfidence", &pool.committee_no_confidence);
        thresholds.ratio("hardForkInitiation", &pool.hard_fork_initiation);
        thresholds.ratio("ppSecurityGroup", &pool.pp_security_group);
        thresholds.all_read("poolVotingThresholds");

        let drep = &params.drep_voting_thresholds;
        let mut thresholds = Members::new(&node.get("dRepVotingThresholds"));
        thresholds.ratio("motionNoConfidence", &drep.motion_no_confidence);
        thresholds.ratio("committeeNormal", &drep.committee_normal);
        thresholds.ratio("committeeNoConfidence", &drep.committee_no_confidence);
        thresholds.ratio("updateToConstitution", &drep.update_to_constitution);
        thresholds.ratio("hardForkInitiation", &drep.hard_fork_initiation);
        thresholds.ratio("ppNetworkGroup", &drep.pp_network_group);
        thresholds.ratio("ppEconomicGroup", &drep.pp_economic_group);
        thresholds.ratio("ppTechnicalGroup", &drep.pp_technical_group);
        thresholds.ratio("ppGovGroup", &drep.pp_gov_group);
        thresholds.ratio("treasuryWithdrawal", &drep.treasury_withdrawal);
        thresholds.all_read("dRepVotingThresholds");

        node.int("committeeMinSize", params.min_committee_size.into());
        node.int("committeeMaxTermLength", params.committee_term_limit.into());
        node.int(
            "govActionLifetime",
            params.governance_action_validity_period.into(),
        );
        node.int(
            "govActionDeposit",
            (&params.governance_action_deposit).into(),
        );
        node.int("dRepDeposit", (&params.drep_deposit).into());
        node.int("dRepActivity", params.drep_inactivity_period.into());
        node.ratio(
            "minFeeRefScriptCostPerByte",
            &params.minfee_refscript_cost_per_byte,
        );
        node.int(
            "maxRefScriptSizePerBlock",
            params.max_ref_script_size_per_block.into(),
        );
        node.int(
            "maxRefScriptSizePerTx",
            params.max_ref_script_size_per_tx.into(),
        );
        node.int(
            "refScriptCostStride",
            params.ref_script_cost_stride.get().into(),
        );
        node.ratio(
            "refScriptCostMultiplier",
            &params.ref_script_cost_multiplier,
        );

        match &params.max_pledge_leverage {
            Nullable::Some(leverage) => node.ratio("maxPledgeLeverage", leverage),
            Nullable::Null => assert!(node.get("maxPledgeLeverage").is_null()),
            Nullable::Undefined => panic!("maxPledgeLeverage is undefined"),
        }

        node.ratio("minPoolMargin", &params.min_pool_margin);
        node.int(
            "leiosAnnouncementPeriodLength",
            params.leios_announcement_period_length.into(),
        );
        node.int(
            "leiosVotePeriodLength",
            params.leios_vote_period_length.into(),
        );
        node.int(
            "leiosDiffusionPeriodLength",
            params.leios_diffusion_period_length.into(),
        );
        node.int("leiosCommitteeSize", params.leios_committee_size.into());
        node.ratio(
            "leiosQuorumStakeThreshold",
            &params.leios_quorum_stake_threshold,
        );
        node.int(
            "maxEndorserBlockReferencesSize",
            params.max_endorser_block_references_size.into(),
        );
        node.int(
            "maxEndorserBlockTxsSize",
            params.max_endorser_block_txs_size.into(),
        );
        node.units(
            "maxEndorserBlockExecutionUnits",
            &params.max_endorser_block_execution_units,
        );
        node.int(
            "maxRefScriptSizePerEndorserBlock",
            params.max_ref_script_size_per_endorser_block.into(),
        );
        node.int(
            "perasMinCandidateBlockAge",
            params.peras_min_candidate_block_age.into(),
        );
        node.ratio("perasHealingFactor", &params.peras_healing_factor);
        node.int("perasCertBoost", params.peras_cert_boost.into());
        node.int(
            "perasTargetCommitteeSize",
            params.peras_target_committee_size.into(),
        );

        match params.peras_bootstrap_round {
            SMaybe::Some(round) => node.int("perasBootstrapRound", round.into()),
            SMaybe::None => assert!(node.get("perasBootstrapRound").is_null()),
        }

        node.ratio(
            "perasQuorumThresholdSafetyMargin",
            &params.peras_quorum_threshold_safety_margin,
        );
        node.int(
            "refInputsCostPerMultiAssetByte",
            (&params.ref_inputs_cost_per_multi_asset_byte).into(),
        );
        node.int(
            "refInputsCostPerDatumByte",
            (&params.ref_inputs_cost_per_datum_byte).into(),
        );

        node.all_read("the protocol parameters");
    }
}
