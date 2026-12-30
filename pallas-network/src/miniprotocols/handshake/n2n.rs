use std::collections::HashMap;

use pallas_codec::minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};
use pallas_codec::utils::skip_array_rest;

/// N2N-specific instantiation of the generic handshake version table.
pub type VersionTable = super::protocol::VersionTable<VersionData>;

const PROTOCOL_V7: u64 = 7;
const PROTOCOL_V8: u64 = 8;
const PROTOCOL_V9: u64 = 9;
const PROTOCOL_V10: u64 = 10;
const PROTOCOL_V11: u64 = 11;
const PROTOCOL_V12: u64 = 12;
const PROTOCOL_V13: u64 = 13;
const PROTOCOL_V14: u64 = 14;
/// N2N protocol version 15.
pub const PROTOCOL_V15: u64 = 15;
/// N2N protocol version 16 (carries the Leios mini-protocols).
pub const PROTOCOL_V16: u64 = 16;

const PEER_SHARING_DISABLED: u8 = 0;

impl VersionTable {
    /// Deprecated: forwards to [`Self::v7_and_above`] for backward compatibility.
    #[deprecated(note = "no longer supported by spec")]
    pub fn v4_and_above(network_magic: u64) -> VersionTable {
        // Older versions are not supported anymore (removed from network-spec.pdf).
        // Try not to break compatibility with older pallas users.
        Self::v7_and_above(network_magic)
    }

    /// Deprecated: forwards to [`Self::v7_and_above`] for backward compatibility.
    #[deprecated(note = "no longer supported by spec")]
    pub fn v6_and_above(network_magic: u64) -> VersionTable {
        // Older versions are not supported anymore (removed from network-spec.pdf).
        // Try not to break compatibility with older pallas users.
        Self::v7_and_above(network_magic)
    }

    /// Build a version table offering N2N protocol versions 7 through 10.
    pub fn v7_to_v10(network_magic: u64) -> VersionTable {
        let values = vec![
            (
                PROTOCOL_V7,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V8,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V9,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V10,
                VersionData::new(network_magic, true, None, None),
            ),
        ]
        .into_iter()
        .collect::<HashMap<u64, VersionData>>();

        VersionTable { values }
    }

    /// Build a version table offering N2N versions 7 and up with `query=false`.
    pub fn v7_and_above(network_magic: u64) -> VersionTable {
        Self::v7_and_above_with_query(network_magic, false)
    }

    /// Build a version table offering N2N versions 7 and up with the given query flag.
    pub fn v7_and_above_with_query(network_magic: u64, query: bool) -> VersionTable {
        let values = vec![
            (
                PROTOCOL_V7,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V8,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V9,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V10,
                VersionData::new(network_magic, true, None, None),
            ),
            (
                PROTOCOL_V11,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V12,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V13,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V14,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
        ]
        .into_iter()
        .collect::<HashMap<u64, VersionData>>();

        VersionTable { values }
    }

    /// Build a version table offering N2N versions 11 and up with `query=false`.
    pub fn v11_and_above(network_magic: u64) -> VersionTable {
        Self::v11_and_above_with_query(network_magic, false)
    }

    /// Build a version table offering N2N versions 11 and up with the given query flag.
    pub fn v11_and_above_with_query(network_magic: u64, query: bool) -> VersionTable {
        let values = vec![
            (
                PROTOCOL_V11,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V12,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V13,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            (
                PROTOCOL_V14,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
        ]
        .into_iter()
        .collect::<HashMap<u64, VersionData>>();

        VersionTable { values }
    }

    /// Build a version table offering only N2N version 16 with `query=false`.
    pub fn only_v16(network_magic: u64) -> VersionTable {
        let values = [(
            PROTOCOL_V16,
            VersionData::new(
                network_magic,
                true,
                Some(PEER_SHARING_DISABLED),
                Some(false),
            ),
        )]
        .into_iter()
        .collect::<HashMap<u64, VersionData>>();

        VersionTable { values }
    }
}

/// Per-version payload for the N2N handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionData {
    /// Network identifier (mainnet / testnet / …).
    pub network_magic: u64,
    /// Whether the peer is initiator-only (no responder duties).
    pub initiator_only_diffusion_mode: bool,
    /// Peer-sharing capability flag, when negotiated.
    pub peer_sharing: Option<u8>,
    /// Whether this exchange is a query-mode handshake.
    pub query: Option<bool>,
}

impl VersionData {
    /// Build a [`VersionData`] from its individual fields.
    pub fn new(
        network_magic: u64,
        initiator_only_diffusion_mode: bool,
        peer_sharing: Option<u8>,
        query: Option<bool>,
    ) -> Self {
        VersionData {
            network_magic,
            initiator_only_diffusion_mode,
            peer_sharing,
            query,
        }
    }
}

/// Mirrors `acceptableVersion` for `NodeToNodeVersionData` in ouroboros-network:
/// the network magic must match; the diffusion mode is initiator-only if either
/// side asks for it; peer sharing is enabled only if both sides enable it; query
/// mode is requested if either side requests it.
impl super::protocol::NegotiateVersionData for VersionData {
    /// Negotiate our payload against the proposed one, per the rules above.
    fn negotiate(&self, proposed: &Self) -> Result<Self, String> {
        if self.network_magic != proposed.network_magic {
            return Err(format!(
                "network magic mismatch: ours {}, proposed {}",
                self.network_magic, proposed.network_magic
            ));
        }

        // Versions 11 and up carry both peer sharing and query; earlier ones carry
        // neither. The two sides must use the same payload shape for a version.
        let (peer_sharing, query) = match (
            (self.peer_sharing, self.query),
            (proposed.peer_sharing, proposed.query),
        ) {
            ((Some(ours), Some(our_query)), (Some(theirs), Some(their_query))) => {
                (Some(ours.min(theirs)), Some(our_query || their_query))
            }
            ((None, None), (None, None)) => (None, None),
            _ => {
                return Err(format!(
                    "version data shape mismatch: ours {self:?}, proposed {proposed:?}"
                ));
            }
        };

        Ok(VersionData {
            network_magic: self.network_magic,
            initiator_only_diffusion_mode: self.initiator_only_diffusion_mode
                || proposed.initiator_only_diffusion_mode,
            peer_sharing,
            query,
        })
    }

    /// True when the query flag is present and set.
    fn is_query(&self) -> bool {
        self.query == Some(true)
    }
}

impl Encode<()> for VersionData {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _ctx: &mut (),
    ) -> Result<(), encode::Error<W::Error>> {
        match (self.peer_sharing, self.query) {
            (Some(peer_sharing), Some(query)) => {
                e.array(4)?
                    .u64(self.network_magic)?
                    .bool(self.initiator_only_diffusion_mode)?
                    .u8(peer_sharing)?
                    .bool(query)?;
            }
            _ => {
                e.array(2)?
                    .u64(self.network_magic)?
                    .bool(self.initiator_only_diffusion_mode)?;
            }
        };

        Ok(())
    }
}

impl<'b> Decode<'b, ()> for VersionData {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut ()) -> Result<Self, decode::Error> {
        let len = d.array()?;
        let network_magic = d.u64()?;
        let initiator_only_diffusion_mode = d.bool()?;
        let peer_sharing = match len {
            Some(4) => Some(d.u8()?),
            _ => None,
        };
        let query = match len {
            Some(4) => Some(d.bool()?),
            _ => None,
        };

        Ok(Self {
            network_magic,
            initiator_only_diffusion_mode,
            peer_sharing,
            query,
        })
    }
}

/// N2N handshake payload whose decoder reads peer sharing and query from every definite array of four or more fields.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtendedVersionData(pub VersionData);

impl Encode<()> for ExtendedVersionData {
    fn encode<W: encode::Write>(
        &self,
        e: &mut Encoder<W>,
        ctx: &mut (),
    ) -> Result<(), encode::Error<W::Error>> {
        self.0.encode(e, ctx)
    }
}

impl<'b> Decode<'b, ()> for ExtendedVersionData {
    fn decode(d: &mut Decoder<'b>, _ctx: &mut ()) -> Result<Self, decode::Error> {
        let len = d.array()?;
        let network_magic = d.u64()?;
        let initiator_only_diffusion_mode = d.bool()?;
        let (peer_sharing, query) = match len {
            Some(n) if n >= 4 => {
                let peer_sharing = Some(d.u8()?);
                let query = Some(d.bool()?);
                skip_array_rest(d, len, 4)?;
                (peer_sharing, query)
            }
            _ => {
                skip_array_rest(d, len, 2)?;
                (None, None)
            }
        };

        Ok(Self(VersionData::new(
            network_magic,
            initiator_only_diffusion_mode,
            peer_sharing,
            query,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::super::protocol::NegotiateVersionData;
    use super::*;

    const MAINNET: u64 = 764824073;

    /// A mainnet cardano-node proposal is accepted as initiator-only with peer sharing disabled.
    #[test]
    fn accepts_a_duplex_peer_sharing_node_as_initiator_only() {
        // What cardano-node proposes for v14 on mainnet.
        let node = VersionData::new(MAINNET, false, Some(1), Some(false));
        let ours = VersionData::new(MAINNET, true, Some(PEER_SHARING_DISABLED), Some(false));

        let accepted = ours.negotiate(&node).unwrap();

        assert_eq!(
            accepted,
            VersionData::new(MAINNET, true, Some(PEER_SHARING_DISABLED), Some(false))
        );
    }

    /// Duplex diffusion and peer sharing survive when both sides offer them.
    #[test]
    fn keeps_duplex_and_peer_sharing_when_both_sides_offer_them() {
        let node = VersionData::new(MAINNET, false, Some(1), Some(false));
        let ours = VersionData::new(MAINNET, false, Some(1), Some(false));

        assert_eq!(ours.negotiate(&node).unwrap(), node);
    }

    /// The connection is initiator-only when either side asks for it.
    #[test]
    fn initiator_only_if_either_side_asks() {
        let ours = VersionData::new(MAINNET, false, Some(0), Some(false));
        let theirs = VersionData::new(MAINNET, true, Some(0), Some(false));

        assert!(
            ours.negotiate(&theirs)
                .unwrap()
                .initiator_only_diffusion_mode
        );
        assert!(
            theirs
                .negotiate(&ours)
                .unwrap()
                .initiator_only_diffusion_mode
        );
    }

    /// Query mode is requested when either side requests it.
    #[test]
    fn query_if_either_side_asks() {
        let ours = VersionData::new(MAINNET, true, Some(0), Some(false));
        let theirs = VersionData::new(MAINNET, true, Some(0), Some(true));

        assert_eq!(ours.negotiate(&theirs).unwrap().query, Some(true));
    }

    /// Only a payload whose query flag is present and set asks for query mode.
    #[test]
    fn is_query_only_when_the_flag_is_set() {
        assert!(VersionData::new(MAINNET, true, Some(0), Some(true)).is_query());
        assert!(!VersionData::new(MAINNET, true, Some(0), Some(false)).is_query());
        assert!(!VersionData::new(MAINNET, true, None, None).is_query());
    }

    /// Pre-v11 payloads carry neither peer sharing nor query and stay that way.
    #[test]
    fn versions_before_11_carry_no_peer_sharing_or_query() {
        let ours = VersionData::new(MAINNET, true, None, None);
        let theirs = VersionData::new(MAINNET, false, None, None);

        assert_eq!(
            ours.negotiate(&theirs).unwrap(),
            VersionData::new(MAINNET, true, None, None)
        );
    }

    /// A legacy payload for a modern version entry is refused in both directions.
    #[test]
    fn refuses_a_legacy_payload_for_a_modern_entry() {
        let ours = VersionData::new(MAINNET, true, Some(0), Some(false));
        let theirs = VersionData::new(MAINNET, false, None, None);

        assert!(ours.negotiate(&theirs).is_err());
        assert!(theirs.negotiate(&ours).is_err());
    }

    /// A payload carrying only one of peer sharing and query is refused.
    #[test]
    fn refuses_a_partial_payload() {
        let ours = VersionData::new(MAINNET, true, Some(0), Some(false));
        let partial = VersionData::new(MAINNET, false, Some(1), None);

        assert!(ours.negotiate(&partial).is_err());
        assert!(partial.negotiate(&partial).is_err());
    }

    /// Payloads for different networks are refused.
    #[test]
    fn refuses_a_different_network_magic() {
        let ours = VersionData::new(MAINNET, true, Some(0), Some(false));
        let theirs = VersionData::new(1, false, Some(1), Some(false));

        assert!(ours.negotiate(&theirs).is_err());
    }

    /// A five-field version 17 payload yields all four fields and consumes every byte.
    #[test]
    fn decodes_five_field_extended_version_data_and_consumes_all_bytes() {
        for (bytes, expected_initiator_only, expected_peer_sharing, expected_query) in [
            ([0x85, 0x18, 0xa4, 0xf4, 0x01, 0xf4, 0xf4], false, 1, false),
            ([0x85, 0x18, 0xa4, 0xf4, 0x00, 0xf5, 0xf4], false, 0, true),
            ([0x85, 0x18, 0xa4, 0xf5, 0x01, 0xf4, 0xf5], true, 1, false),
        ] {
            let mut decoder = Decoder::new(&bytes);

            let data: ExtendedVersionData = decoder.decode().unwrap();

            assert_eq!(
                data,
                ExtendedVersionData(VersionData::new(
                    164,
                    expected_initiator_only,
                    Some(expected_peer_sharing),
                    Some(expected_query),
                ))
            );
            assert_eq!(decoder.position(), bytes.len());
        }
    }

    /// Malformed five-field payloads return a decode error.
    #[test]
    fn refuses_malformed_five_field_extended_version_data() {
        let cases: &[&[u8]] = &[
            &[0x85, 0x18, 0xa4, 0xf4, 0xf4, 0xf4, 0xf4],
            &[0x85, 0x18, 0xa4, 0xf4, 0x19, 0x01, 0x00, 0xf4, 0xf4],
            &[0x85, 0x18, 0xa4, 0xf4, 0x20, 0xf4, 0xf4],
            &[0x85, 0x18, 0xa4, 0xf4, 0x01, 0x01, 0xf4],
            &[0x85, 0x18, 0xa4, 0xf4, 0x01, 0xf4, 0x42, 0xaa],
            &[0x85, 0x18, 0xa4, 0xf4],
            &[0x85, 0x18, 0xa4, 0xf4, 0x01],
            &[0x85, 0x18, 0xa4, 0xf4, 0x01, 0xf4],
        ];

        for bytes in cases {
            assert!(
                Decoder::new(bytes).decode::<ExtendedVersionData>().is_err(),
                "{bytes:02x?}"
            );
        }
    }

    /// Handshake messages with two- and four-field version data re-encode to their own bytes.
    #[test]
    fn extended_version_data_messages_round_trip() {
        for hex_message in [
            "8200a10e8400f401f4",
            "8200a20d8401f501f40e8402f501f4",
            "83010e8401f401f4",
            "8200a1078218a4f5",
        ] {
            let bytes = hex::decode(hex_message).unwrap();

            let message: super::super::Message<ExtendedVersionData> =
                pallas_codec::minicbor::decode(&bytes).unwrap();

            assert_eq!(
                pallas_codec::minicbor::to_vec(&message).unwrap(),
                bytes,
                "{hex_message}"
            );
        }
    }

    /// A three-item or indefinite payload leaves peer sharing and query absent and consumes every byte.
    #[test]
    fn decodes_short_and_indefinite_extended_version_data_and_consumes_all_bytes() {
        let cases: &[&[u8]] = &[
            &[0x83, 0x18, 0xa4, 0xf4, 0x01],
            &[0x9f, 0x18, 0xa4, 0xf4, 0x01, 0xf4, 0xf4, 0xff],
        ];

        for bytes in cases {
            let mut decoder = Decoder::new(bytes);

            let data: ExtendedVersionData = decoder.decode().unwrap();

            assert_eq!(
                data,
                ExtendedVersionData(VersionData::new(164, false, None, None)),
                "{bytes:02x?}"
            );
            assert_eq!(decoder.position(), bytes.len(), "{bytes:02x?}");
        }
    }

    /// A two-field pre-v11 payload leaves peer sharing and query absent.
    #[test]
    fn decodes_two_field_extended_version_data() {
        let bytes = [0x82, 0x18, 0xa4, 0xf5];
        let mut decoder = Decoder::new(&bytes);

        let data: ExtendedVersionData = decoder.decode().unwrap();

        assert_eq!(
            data,
            ExtendedVersionData(VersionData::new(164, true, None, None))
        );
        assert_eq!(decoder.position(), bytes.len());
    }

    /// `PROTOCOL_V15` and `PROTOCOL_V16` carry the expected version numbers.
    #[test]
    fn v15_and_v16_constants() {
        assert_eq!(PROTOCOL_V15, 15);
        assert_eq!(PROTOCOL_V16, 16);
    }

    /// `only_v16` builds a single-entry table with four-field version data.
    #[test]
    fn only_v16_builds_one_four_field_entry() {
        let table = VersionTable::only_v16(1);

        assert_eq!(table.values.len(), 1);
        assert_eq!(
            table.values.get(&PROTOCOL_V16),
            Some(&VersionData::new(1, true, Some(0), Some(false)))
        );
    }

    /// `only_v16` encodes to one map entry with a four-field version-data array and round-trips.
    #[test]
    fn only_v16_encodes_one_entry_with_four_fields() {
        let expected = [0xa1, 0x10, 0x84, 0x01, 0xf5, 0x00, 0xf4];
        let table = VersionTable::only_v16(1);

        let bytes = pallas_codec::minicbor::to_vec(&table).unwrap();
        assert_eq!(bytes, expected);

        let decoded: VersionTable = pallas_codec::minicbor::decode(&bytes).unwrap();
        assert_eq!(decoded.values, table.values);
    }

    /// Existing tables do not offer versions 15 or 16.
    #[test]
    fn existing_tables_omit_v15_and_v16() {
        for (name, table) in [
            ("v7_and_above", VersionTable::v7_and_above(1)),
            (
                "v7_and_above_with_query",
                VersionTable::v7_and_above_with_query(1, true),
            ),
            ("v11_and_above", VersionTable::v11_and_above(1)),
            (
                "v11_and_above_with_query",
                VersionTable::v11_and_above_with_query(1, true),
            ),
        ] {
            assert!(!table.values.contains_key(&PROTOCOL_V15), "{name}");
            assert!(!table.values.contains_key(&PROTOCOL_V16), "{name}");
        }
    }
}
