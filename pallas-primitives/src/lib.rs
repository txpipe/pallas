//! Era-aware Cardano ledger types with their CBOR codecs.
//!
//! This is the data layer that the rest of the Pallas ledger crates sit on:
//! [`pallas-traverse`] gives you a multi-era read API over these types,
//! [`pallas-validate`] applies ledger rules to them, and [`pallas-txbuilder`]
//! builds new ones.
//!
//! If you need raw, era-specific access to a `Tx`, `Block`, or `PlutusData`,
//! you want this crate. If you'd rather work over many eras through one
//! interface, reach for [`pallas-traverse`].
//!
//! [`pallas-traverse`]: https://crates.io/crates/pallas-traverse
//! [`pallas-validate`]: https://crates.io/crates/pallas-validate
//! [`pallas-txbuilder`]: https://crates.io/crates/pallas-txbuilder
//!
//! # Usage
//!
//! ```no_run
//! use pallas_codec::minicbor;
//! use pallas_primitives::conway;
//!
//! # let cbor_bytes: Vec<u8> = vec![];
//! let tx: conway::Tx = minicbor::decode(&cbor_bytes)?;
//!
//! for input in tx.transaction_body.inputs.iter() {
//!     println!("{:?}#{}", input.transaction_id, input.index);
//! }
//! # Ok::<_, Box<dyn std::error::Error>>(())
//! ```
//!
//! # Overview
//!
//! - [`byron`], [`alonzo`], [`babbage`], [`conway`] — one module per era,
//!   each exposing the era's `Block`, `Tx`, `TransactionInput`,
//!   `TransactionOutput`, `Value`, `Certificate`, `Metadata`, witness sets,
//!   and so on. A fifth module, `dijkstra`, covers the Dijkstra era behind the `dijkstra` feature.
//! - `plutus_data` — re-exported [`PlutusData`], [`BigInt`], and helpers
//!   shared across eras.
//! - `framework` — common type aliases and codec primitives
//!   ([`AddrKeyhash`], [`Coin`], [`PolicyId`], [`RationalNumber`],
//!   [`StakeCredential`], [`TransactionInput`], [`ExUnits`],
//!   [`PlutusScript`], …).
//! - Re-exports from [`pallas-codec`] ([`Bytes`], [`KeepRaw`],
//!   [`KeyValuePairs`], [`NonEmptySet`], [`Set`], [`Nullable`], …) and
//!   [`pallas-crypto`] ([`struct@Hash`]).
//!
//! [`pallas-codec`]: https://crates.io/crates/pallas-codec
//! [`pallas-crypto`]: https://crates.io/crates/pallas-crypto
//!
//! # Feature flags
//!
//! - `relaxed` — relax some validation invariants applied during decoding;
//!   useful for round-tripping non-canonical historical artifacts.
//! - `dijkstra` — adds the `dijkstra` module. Its API may still change in a
//!   minor release. Cargo turns a feature on for the whole build.
//! - `unstable` — compatibility alias for `dijkstra`.
//!
//! # Usage as part of `pallas`
//!
//! When depending on the umbrella [`pallas`] crate, this crate is re-exported
//! as `pallas::ledger::primitives`.
//!
//! [`pallas`]: https://crates.io/crates/pallas

mod flat_enum;
mod framework;
mod metadatum;
mod native_script;
mod plutus_data;

/// Ledger primitives for the Alonzo era (smart contracts).
pub mod alonzo;
/// Ledger primitives for the Babbage era (reference inputs / inline datums).
pub mod babbage;
/// Ledger primitives for the Byron era.
pub mod byron;
/// Ledger primitives for the Conway era (governance).
pub mod conway;
/// Ledger primitives for the Dijkstra era (inline transactions, Leios).
#[cfg(feature = "dijkstra")]
pub mod dijkstra;
pub use plutus_data::*;

pub use framework::*;

pub use pallas_codec::codec_by_datatype;

pub use pallas_codec::utils::{
    Bytes, Int, KeepRaw, KeyValuePairs, MaybeIndefArray, NonEmptySet, NonZeroInt, Nullable,
    PositiveCoin, Set,
};
pub use pallas_crypto::hash::Hash;

use num_bigint as big;
use pallas_codec::minicbor::{self, Decode, Encode, data::Tag};
use pallas_codec::utils::{decode_text_def_or_indef, skip_array_rest};
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

// ----- Common type definitions

/// Hash of a Cardano address verification key (Blake2b-224).
pub type AddrKeyhash = Hash<28>;

/// Token name within a multi-asset bundle (raw bytes, up to 32 long).
pub type AssetName = Bytes;

/// Quantity in lovelace.
pub type Coin = u64;

/// Plutus cost model: ordered list of per-primitive cost coefficients.
pub type CostModel = Vec<i64>;

/// Hash of a Plutus datum (Blake2b-256).
pub type DatumHash = Hash<32>;

/// DNS name (A or SRV record) used in relay declarations.
pub type DnsName = String;

/// Epoch number on the Cardano chain.
pub type Epoch = u64;

/// Plutus script execution budget: memory and step units.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone, Copy)]
pub struct ExUnits {
    /// Memory units consumed.
    #[n(0)]
    pub mem: u64,
    /// CPU step units consumed.
    #[n(1)]
    pub steps: u64,
}

/// Per-unit prices used to convert [`ExUnits`] into fee lovelace.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct ExUnitPrices {
    /// Price per memory unit.
    #[n(0)]
    pub mem_price: PositiveInterval,

    /// Price per CPU step.
    #[n(1)]
    pub step_price: PositiveInterval,
}

/// Hash identifying a genesis configuration.
pub type Genesishash = Bytes;

/// Hash of a genesis delegate certificate.
pub type GenesisDelegateHash = Bytes;

/// IPv4 address bytes (4 bytes, big-endian).
pub type IPv4 = Bytes;

/// IPv6 address bytes (16 bytes, big-endian).
pub type IPv6 = Bytes;

/// Transaction metadata map, keyed by label.
pub type Metadata = BTreeMap<MetadatumLabel, Metadatum>;

/// Single metadata value of any supported CBOR shape.
///
/// The CBOR codec, `Clone` and `Ord` never recurse per nesting level, so
/// chain-deep metadata decodes, encodes, copies and compares on any stack,
/// and [`pallas_codec::tree`] can traverse it through `IndexedNode`.
/// `Debug`, `Drop` and Serde still recurse.
#[derive(Serialize, Deserialize, Debug)]
pub enum Metadatum {
    /// Integer (signed or unsigned, up to 64 bits).
    Int(Int),
    /// Raw byte string.
    Bytes(Bytes),
    /// UTF-8 text string.
    Text(String),
    /// Ordered list of metadata values.
    Array(Vec<Metadatum>),
    /// Map of metadata values keyed by metadata values.
    Map(KeyValuePairs<Metadatum, Metadatum>),
}

/// Top-level metadata label (CIP-10 / CIP-25 / etc.).
pub type MetadatumLabel = u64;

/// The network this artifact targets (encoded as a small CBOR enum).
#[derive(
    Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy,
)]
#[cbor(index_only)]
pub enum NetworkId {
    /// The Cardano testnet.
    #[n(0)]
    Testnet,
    /// The Cardano mainnet.
    #[n(1)]
    Mainnet,
}

impl From<NetworkId> for u8 {
    fn from(network_id: NetworkId) -> u8 {
        match network_id {
            NetworkId::Testnet => 0,
            NetworkId::Mainnet => 1,
        }
    }
}

impl TryFrom<u8> for NetworkId {
    type Error = ();

    fn try_from(i: u8) -> Result<Self, Self::Error> {
        match i {
            0 => Ok(Self::Testnet),
            1 => Ok(Self::Mainnet),
            _ => Err(()),
        }
    }
}

/// Praos nonce used as input to the leader-selection schedule.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct Nonce {
    /// Discriminator selecting how the nonce was produced.
    #[n(0)]
    pub variant: NonceVariant,

    /// Hash payload, present when `variant` is [`NonceVariant::Nonce`].
    #[n(1)]
    pub hash: Option<Hash<32>>,
}

/// Discriminator for [`Nonce`]: neutral (genesis) or hashed.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
#[cbor(index_only)]
pub enum NonceVariant {
    /// Initial neutral nonce, with no hash payload.
    #[n(0)]
    NeutralNonce,

    /// A hashed nonce; the payload lives in [`Nonce::hash`].
    #[n(1)]
    Nonce,
}

/// Raw bytes of a Plutus script of language version `VERSION` (1, 2, or 3).
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
#[cbor(transparent)]
pub struct PlutusScript<const VERSION: usize>(pub Bytes);

impl<const VERSION: usize> AsRef<[u8]> for PlutusScript<VERSION> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// Hash of a minting policy (Blake2b-224).
pub type PolicyId = Hash<28>;

/// Hash of a stake pool's cold key (Blake2b-224).
pub type PoolKeyhash = Hash<28>;

/// Stake pool metadata reference: URL plus the hash of the pointed-to JSON.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct PoolMetadata {
    /// URL serving the pool metadata JSON.
    #[n(0)]
    #[cbor(decode_with = "decode_text_def_or_indef")]
    pub url: String,

    /// Hash of the JSON document served at `url`.
    #[n(1)]
    pub hash: PoolMetadataHash,
}

/// Hash of stake pool metadata (Blake2b-256).
pub type PoolMetadataHash = Bytes;

/// TCP/UDP port number.
pub type Port = u32;

/// Rational number guaranteed to be strictly positive.
pub type PositiveInterval = RationalNumber;

/// Protocol version: `(major, minor)`.
pub type ProtocolVersion = (u64, u64);

/// Decoders for a [`ProtocolVersion`] field written as an array of either length form.
pub(crate) mod protocol_version {
    use super::ProtocolVersion;
    use pallas_codec::minicbor::{self, data::Type, decode::Error};
    use pallas_codec::utils::decode_array;

    /// Decodes a [`ProtocolVersion`].
    pub fn decode<Ctx>(
        d: &mut minicbor::Decoder<'_>,
        ctx: &mut Ctx,
    ) -> Result<ProtocolVersion, Error> {
        decode_array(d, |a| Ok((a.decode_with(ctx)?, a.decode_with(ctx)?)))
    }

    /// Decodes an optional [`ProtocolVersion`], reading a null as `None`.
    pub fn decode_option<Ctx>(
        d: &mut minicbor::Decoder<'_>,
        ctx: &mut Ctx,
    ) -> Result<Option<ProtocolVersion>, Error> {
        if d.datatype()? == Type::Null {
            d.skip()?;
            return Ok(None);
        }
        decode(d, ctx).map(Some)
    }
}

/// On-chain rational number, encoded as a CBOR tag-30 array of `[num, den]`.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct RationalNumber {
    /// Numerator of the rational.
    pub numerator: u64,
    /// Denominator of the rational.
    pub denominator: u64,
}

// The ledger reads a rational (`decodeRationalWithTag`) as a definite or an
// indefinite-length array of two integers of any size, big integers under
// tags 2 and 3 included, and reduces the fraction before checking that it
// fits. Numerator and denominator that already fit are kept as written.
impl<'b, C> minicbor::decode::Decode<'b, C> for RationalNumber {
    fn decode(d: &mut minicbor::Decoder<'b>, _: &mut C) -> Result<Self, minicbor::decode::Error> {
        // TODO: Enforce tag == 30
        d.tag()?;
        let start = d.position();
        let len = d.array()?;
        let numerator = decode_integer(d)?;
        let denominator = decode_integer(d)?;
        skip_array_rest(d, len, 2)?;

        let fits = |n: &big::BigInt, d: &big::BigInt| {
            Some((u64::try_from(n).ok()?, u64::try_from(d).ok()?))
        };
        let (numerator, denominator) = fits(&numerator, &denominator)
            .or_else(|| {
                let (n, d) = reduce(numerator, denominator)?;
                fits(&n, &d)
            })
            .ok_or_else(|| {
                minicbor::decode::Error::message("rational out of the range of u64").at(start)
            })?;

        Ok(RationalNumber {
            numerator,
            denominator,
        })
    }
}

/// Decodes a CBOR integer of any size: major types 0 and 1, or a big integer
/// under tag 2 (non-negative) or tag 3 (negative).
fn decode_integer(d: &mut minicbor::Decoder<'_>) -> Result<big::BigInt, minicbor::decode::Error> {
    use minicbor::data::{IanaTag, Type};

    match d.datatype()? {
        Type::Tag => {
            let start = d.position();
            let tag = d.tag()?;
            let mut bytes = Vec::new();
            for chunk in d.bytes_iter()? {
                bytes.extend_from_slice(chunk?);
            }
            let magnitude = big::BigInt::from(big::BigUint::from_bytes_be(&bytes));
            if tag == Tag::from(IanaTag::PosBignum) {
                Ok(magnitude)
            } else if tag == Tag::from(IanaTag::NegBignum) {
                Ok(big::BigInt::from(-1) - magnitude)
            } else {
                Err(minicbor::decode::Error::message("expected an integer").at(start))
            }
        }
        _ => Ok(big::BigInt::from(i128::from(d.int()?))),
    }
}

/// The most division steps Euclid's algorithm is given. A fraction whose
/// lowest terms fit in `u64` never needs more than 93: the steps depend only
/// on the reduced pair, and the slowest pairs are consecutive Fibonacci
/// numbers, of which the largest below 2^64 are the 92nd and 93rd.
const MAX_REDUCE_STEPS: usize = 128;

/// The fraction in lowest terms with a positive denominator, as Haskell's
/// `%` gives it; `None` for a zero denominator, or once it is certain that
/// the lowest terms do not fit in `u64`.
///
/// Every quotient Euclid's algorithm finds is at most the larger of the two
/// reduced terms, so a quotient of more than 64 bits, like a step past
/// [`MAX_REDUCE_STEPS`], means the result is out of range. Stopping there
/// keeps the work linear in the size of the input.
fn reduce(numerator: big::BigInt, denominator: big::BigInt) -> Option<(big::BigInt, big::BigInt)> {
    let (mut a, mut b) = (
        numerator.magnitude().clone(),
        denominator.magnitude().clone(),
    );
    if b.bits() == 0 {
        return None;
    }
    let mut steps = 0;
    while b.bits() != 0 {
        if steps == MAX_REDUCE_STEPS || a.bits().saturating_sub(b.bits()) > 65 {
            return None;
        }
        steps += 1;
        let r = &a % &b;
        a = b;
        b = r;
    }
    let gcd = big::BigInt::from(a);
    let (n, d) = (numerator / &gcd, denominator / &gcd);
    if d.sign() == big::Sign::Minus {
        Some((-n, -d))
    } else {
        Some((n, d))
    }
}

impl<C> minicbor::encode::Encode<C> for RationalNumber {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.tag(Tag::new(30))?;
        e.array(2)?;
        e.encode_with(self.numerator, ctx)?;
        e.encode_with(self.denominator, ctx)?;
        Ok(())
    }
}

/// Network endpoint declared by a stake pool's relay.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub enum Relay {
    /// IP-based relay with optional port and either or both IPv4/IPv6.
    SingleHostAddr(Option<Port>, Option<IPv4>, Option<IPv6>),
    /// DNS A-record relay with optional port and a hostname.
    SingleHostName(Option<Port>, DnsName),
    /// DNS SRV-record relay (port and host both come from the SRV record).
    MultiHostName(DnsName),
}

impl<'b, C> minicbor::decode::Decode<'b, C> for Relay {
    fn decode(d: &mut minicbor::Decoder<'b>, ctx: &mut C) -> Result<Self, minicbor::decode::Error> {
        let len = d.array()?;
        let variant = d.u16()?;

        let (relay, read) = match variant {
            0 => (
                Relay::SingleHostAddr(
                    d.decode_with(ctx)?,
                    d.decode_with(ctx)?,
                    d.decode_with(ctx)?,
                ),
                4,
            ),
            1 => (
                Relay::SingleHostName(d.decode_with(ctx)?, decode_text_def_or_indef(d, ctx)?),
                3,
            ),
            2 => (Relay::MultiHostName(decode_text_def_or_indef(d, ctx)?), 2),
            _ => {
                return Err(minicbor::decode::Error::message(
                    "invalid variant id for Relay",
                ));
            }
        };

        skip_array_rest(d, len, read)?;
        Ok(relay)
    }
}

impl<C> minicbor::encode::Encode<C> for Relay {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match self {
            Relay::SingleHostAddr(a, b, c) => {
                e.array(4)?;
                e.encode_with(0, ctx)?;
                e.encode_with(a, ctx)?;
                e.encode_with(b, ctx)?;
                e.encode_with(c, ctx)?;

                Ok(())
            }
            Relay::SingleHostName(a, b) => {
                e.array(3)?;
                e.encode_with(1, ctx)?;
                e.encode_with(a, ctx)?;
                e.encode_with(b, ctx)?;

                Ok(())
            }
            Relay::MultiHostName(a) => {
                e.array(2)?;
                e.encode_with(2, ctx)?;
                e.encode_with(a, ctx)?;

                Ok(())
            }
        }
    }
}

/// Reward-account bytes (network header byte plus stake-credential hash).
pub type RewardAccount = Bytes;

/// Hash of a script (Blake2b-224).
pub type ScriptHash = Hash<28>;

#[derive(Serialize, Deserialize, Debug, PartialEq, PartialOrd, Eq, Ord, Clone, Hash, Encode)]
// !! NOTE / IMPORTANT !!
// It is tempting to swap the order of the two constructors so that AddrKeyHash
// comes first. This indeed nicely maps the binary representation which
// associates 0 to AddrKeyHash and 1 to ScriptHash.
//
// However, for historical reasons, the ScriptHash variant comes first in the
// Haskell reference codebase. From this ordering is derived the `PartialOrd`
// and `Ord` instances; which impacts how Maps/Dictionnaries indexed by
// StakeCredential will be ordered. So, it is crucial to preserve this quirks to
// avoid hard to troubleshoot issues down the line.
#[cbor(flat)]
/// On-chain credential controlling a stake address: a script or a key hash.
pub enum StakeCredential {
    /// Stake credential backed by a script hash.
    #[n(1)]
    ScriptHash(#[n(0)] ScriptHash),
    /// Stake credential backed by a verification-key hash.
    #[n(0)]
    AddrKeyhash(#[n(0)] AddrKeyhash),
}

flat_enum::decode_flat_enum!(StakeCredential,
    0 => AddrKeyhash(hash),
    1 => ScriptHash(hash),
);

/// Index of a transaction within its containing block.
pub type TransactionIndex = u32;

/// Reference to a transaction output: `(tx_hash, output_index)`.
#[derive(
    Serialize,
    Deserialize,
    Encode,
    Decode,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Clone,
    std::hash::Hash,
)]
pub struct TransactionInput {
    /// Hash of the transaction that produced the output.
    #[n(0)]
    pub transaction_id: Hash<32>,

    /// Index of the output within that transaction.
    #[n(1)]
    pub index: u64,
}

/// Rational number constrained to the closed interval [0, 1].
pub type UnitInterval = RationalNumber;

/// VRF certificate: the output bytes followed by the proof bytes.
#[derive(Serialize, Deserialize, Encode, Decode, Debug, PartialEq, Eq, Clone)]
pub struct VrfCert(
    /// VRF output bytes.
    #[n(0)]
    pub Bytes,
    /// VRF proof bytes.
    #[n(1)]
    pub Bytes,
);

/// Hash of a VRF verification key (Blake2b-256).
pub type VrfKeyhash = Hash<32>;

#[cfg(test)]
mod tests {
    use super::{PoolMetadata, RationalNumber, Relay, reduce};
    use pallas_codec::minicbor;

    const ABC: [&str; 2] = ["63616263", "7f6161626263ff"];

    #[test]
    fn pool_metadata_url_decodes_in_either_length_form() {
        for url in ABC {
            let raw = hex::decode(format!("82{url}43010203")).unwrap();
            let metadata: PoolMetadata = minicbor::decode(&raw).unwrap();
            assert_eq!(metadata.url, "abc", "{url}");
            assert_eq!(*metadata.hash, vec![1, 2, 3], "{url}");
        }
    }

    #[test]
    fn relay_strings_decode_in_either_length_form() {
        for name in ABC {
            let raw = hex::decode(format!("8301f6{name}")).unwrap();
            let relay: Relay = minicbor::decode(&raw).unwrap();
            assert_eq!(relay, Relay::SingleHostName(None, "abc".into()), "{name}");

            let raw = hex::decode(format!("8202{name}")).unwrap();
            let relay: Relay = minicbor::decode(&raw).unwrap();
            assert_eq!(relay, Relay::MultiHostName("abc".into()), "{name}");
        }
    }

    #[test]
    fn rationals_decode_as_the_ledger_reads_them() {
        let two_70 = format!("c249 40{}", "00".repeat(8));
        let two_71 = format!("c249 80{}", "00".repeat(8));
        let cases = [
            ("820102", (1, 2)),
            ("9f0102ff", (1, 2)),
            // Kept as written when both fit.
            ("820204", (2, 4)),
            ("9f0204ff", (2, 4)),
            ("82c2410102", (1, 2)),
            // Negative, or too large, then reduced.
            ("822021", (1, 2)),
            ("9f2021ff", (1, 2)),
            ("82c3410021", (1, 2)),
            (&format!("82{two_70}{two_71}"), (1, 2)),
            (&format!("9f{two_70}{two_71}ff"), (1, 2)),
            (
                &format!("82{two_70}c2490{}", "1".to_string() + &"00".repeat(8)),
                (64, 1),
            ),
        ];
        for (pair, (numerator, denominator)) in cases {
            let cbor = hex::decode(format!("d81e{pair}").replace(' ', "")).unwrap();
            let rational: RationalNumber = minicbor::decode(&cbor).expect(pair);
            assert_eq!(
                rational,
                RationalNumber {
                    numerator,
                    denominator
                },
                "{pair}"
            );
        }

        for pair in [
            // Out of range once reduced, negative, or a zero denominator
            // that has to be reduced.
            format!("8201{two_70}"),
            "822002".to_string(),
            "822000".to_string(),
            // Short of two integers, or not closed.
            "9f01ff".to_string(),
            "9f0102".to_string(),
            "82c4410102".to_string(),
        ] {
            let cbor = hex::decode(format!("d81e{pair}").replace(' ', "")).unwrap();
            assert!(minicbor::decode::<RationalNumber>(&cbor).is_err(), "{pair}");
        }

        // Encoding writes the definite form of the value kept.
        let rational: RationalNumber =
            minicbor::decode(&hex::decode("d81e9f2021ff").unwrap()).unwrap();
        assert_eq!(
            minicbor::to_vec(&rational).unwrap(),
            hex::decode("d81e820102").unwrap()
        );
    }

    /// A rational of two big integers, `d81e82 c2.. c2..`.
    fn big_rational(numerator: &num_bigint::BigUint, denominator: &num_bigint::BigUint) -> Vec<u8> {
        let mut cbor = vec![0xd8, 0x1e, 0x82];
        for n in [numerator, denominator] {
            let bytes = n.to_bytes_be();
            cbor.push(0xc2);
            cbor.push(0x5a);
            cbor.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            cbor.extend_from_slice(&bytes);
        }
        cbor
    }

    #[test]
    fn large_rationals_reduce_in_bounded_work() {
        use num_bigint::BigUint;

        // The two largest consecutive Fibonacci numbers below 2^64 take the
        // most steps of any pair that fits.
        let (mut a, mut b) = (1u64, 1u64);
        while let Some(c) = a.checked_add(b) {
            (a, b) = (b, c);
        }
        let factor = (BigUint::from(1u8) << 20_000) + 12_345u32;
        for (numerator, denominator) in [(a, b), (b, a), (0, b), (u64::MAX, 1), (1, u64::MAX)] {
            let cbor = big_rational(&(&factor * numerator), &(&factor * denominator));
            let rational: RationalNumber = minicbor::decode(&cbor).unwrap();
            let expected = if numerator == 0 {
                (0, 1)
            } else {
                (numerator, denominator)
            };
            assert_eq!((rational.numerator, rational.denominator), expected);
        }

        // Pairs that cannot fit are refused without running to the end:
        // consecutive Fibonacci numbers far past 2^64, a quotient too wide,
        // and one that only shows up after the first step.
        let (mut x, mut y) = (BigUint::from(1u8), BigUint::from(1u8));
        while y.bits() < 60_000 {
            let z = &x + &y;
            x = y;
            y = z;
        }
        let one = BigUint::from(1u8);
        let wide = &one << 60_000;
        for (numerator, denominator) in [
            (&x, &y),
            (&y, &x),
            (&wide, &(&one << 100)),
            (&(&wide + &one), &wide),
        ] {
            let started = std::time::Instant::now();
            let cbor = big_rational(numerator, denominator);
            assert!(minicbor::decode::<RationalNumber>(&cbor).is_err());
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
        }
    }

    #[test]
    fn rational_bignums_and_negative_integers_decode_and_reduce() {
        let neg_two_70_over_71 = format!("82c3493f{}c3497f{}", "ff".repeat(8), "ff".repeat(8));
        let cases = [
            ("82c34102c34105", (1, 2)),
            (&neg_two_70_over_71, (1, 2)),
            ("82c25f41014100ff02", (256, 2)),
            ("82c35f41014101ff21", (129, 1)),
            ("82c24001", (0, 1)),
            ("82c34021", (1, 2)),
            ("823bffffffffffffffff21", (9_223_372_036_854_775_808, 1)),
            ("820021", (0, 1)),
        ];
        for (pair, (numerator, denominator)) in cases {
            let cbor = hex::decode(format!("d81e{pair}")).unwrap();
            let rational: RationalNumber = minicbor::decode(&cbor).expect(pair);
            assert_eq!(
                rational,
                RationalNumber {
                    numerator,
                    denominator
                },
                "{pair}"
            );
        }

        for pair in ["820121", "80", "9fff"] {
            let cbor = hex::decode(format!("d81e{pair}")).unwrap();
            assert!(minicbor::decode::<RationalNumber>(&cbor).is_err(), "{pair}");
        }
    }

    #[test]
    fn reduce_stops_at_its_step_and_bit_difference_bounds() {
        use num_bigint::BigInt;

        let mut fibs = vec![BigInt::from(0u8), BigInt::from(1u8)];
        while fibs.len() <= 131 {
            let next = &fibs[fibs.len() - 1] + &fibs[fibs.len() - 2];
            fibs.push(next);
        }

        assert_eq!(
            reduce(fibs[130].clone(), fibs[129].clone()),
            Some((fibs[130].clone(), fibs[129].clone()))
        );
        assert_eq!(reduce(fibs[131].clone(), fibs[130].clone()), None);
        assert_eq!(reduce(BigInt::from(1u8) << 66, BigInt::from(1u8)), None);
    }

    #[test]
    fn rational_with_maximum_valid_bit_difference_reduces() {
        use num_bigint::BigUint;

        let factor = (BigUint::from(1u8) << 65) - 1u8;
        let cbor = big_rational(&(&factor * u64::MAX), &factor);
        let rational: RationalNumber = minicbor::decode(&cbor).unwrap();
        assert_eq!((rational.numerator, rational.denominator), (u64::MAX, 1));
    }

    #[test]
    fn a_rational_reads_its_denominator_past_the_end_of_a_short_definite_array() {
        let mut d = minicbor::Decoder::new(&[0xd8, 0x1e, 0x81, 0x01, 0x02]);
        let rational: RationalNumber = d.decode().unwrap();
        assert_eq!((rational.numerator, rational.denominator), (1, 2));
        assert_eq!(d.position(), 5);
    }

    #[test]
    fn a_version_of_two_numbers_decodes_in_either_length_form() {
        for version in ["82031a8a26c280", "9f031a8a26c280ff"] {
            let raw = hex::decode(version).unwrap();
            let mut d = minicbor::Decoder::new(&raw);
            let decoded = super::protocol_version::decode(&mut d, &mut ()).unwrap();
            assert_eq!(decoded, (3, 2317795968), "{version}");
            assert_eq!(d.position(), raw.len(), "{version}");
        }
    }
}
