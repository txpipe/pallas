use std::collections::HashMap;

use pallas_codec::minicbor::{Decode, Decoder, Encode, Encoder, decode, encode};
use pallas_codec::utils::skip_array_rest;

pub type VersionTable = super::VersionTable<VersionData>;

const PROTOCOL_V7: u64 = 7;
const PROTOCOL_V8: u64 = 8;
const PROTOCOL_V9: u64 = 9;
const PROTOCOL_V10: u64 = 10;
const PROTOCOL_V11: u64 = 11;
const PROTOCOL_V12: u64 = 12;
const PROTOCOL_V13: u64 = 13;
const PROTOCOL_V14: u64 = 14;
const PROTOCOL_V15: u64 = 15;
const PROTOCOL_V16: u64 = 16;

const PEER_SHARING_DISABLED: u8 = 0;

/// Minimum N2N protocol version that carries the Leios overlay. The Haskell node
/// runs the leios-notify / leios-fetch mini-protocols only on connections that
/// negotiated version 16 or higher; version 15 is mainline's SRV support and has
/// no Leios mini-protocols, so opening them on a v15 connection gets it reset.
pub const LEIOS_MIN_VERSION: u64 = PROTOCOL_V16;

impl VersionTable {
    /// Builds a version table for v4 and above (deprecated, delegates to v7).
    #[deprecated(note = "no longer supported by spec")]
    pub fn v4_and_above(network_magic: u64) -> VersionTable {
        // Older versions are not supported anymore (removed from network-spec.pdf).
        // Try not to break compatibility with older pallas users.
        Self::v7_and_above(network_magic)
    }

    /// Builds a version table for v6 and above (deprecated, delegates to v7).
    #[deprecated(note = "no longer supported by spec")]
    pub fn v6_and_above(network_magic: u64) -> VersionTable {
        // Older versions are not supported anymore (removed from network-spec.pdf).
        // Try not to break compatibility with older pallas users.
        Self::v7_and_above(network_magic)
    }

    /// Builds a version table containing only versions 7 through 10.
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

    /// Builds a version table for v7 and above with query mode disabled.
    pub fn v7_and_above(network_magic: u64) -> VersionTable {
        Self::v7_and_above_with_query(network_magic, false)
    }

    /// Builds a version table for v7 and above, optionally enabling query mode.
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
            (
                PROTOCOL_V15,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            #[cfg(feature = "dijkstra")]
            (
                PROTOCOL_V16,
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

    /// Builds a version table for v11 and above with query mode disabled.
    pub fn v11_and_above(network_magic: u64) -> VersionTable {
        Self::v11_and_above_with_query(network_magic, false)
    }

    /// Builds a version table for v11 and above, optionally enabling query mode.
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
            (
                PROTOCOL_V15,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            #[cfg(feature = "dijkstra")]
            (
                PROTOCOL_V16,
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

    /// Builds a version table for v15 and above with query mode disabled.
    pub fn v15_and_above(network_magic: u64) -> VersionTable {
        Self::v15_and_above_with_query(network_magic, false)
    }

    /// Builds a version table for v15 and above, optionally enabling query mode.
    pub fn v15_and_above_with_query(network_magic: u64, query: bool) -> VersionTable {
        let values = vec![
            (
                PROTOCOL_V15,
                VersionData::new(
                    network_magic,
                    true,
                    Some(PEER_SHARING_DISABLED),
                    Some(query),
                ),
            ),
            #[cfg(feature = "dijkstra")]
            (
                PROTOCOL_V16,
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
}

/// Version-specific data exchanged during a node-to-node handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionData {
    /// The network magic identifying the Cardano network.
    pub network_magic: u64,
    /// Whether the initiator operates in diffusion-only mode.
    pub initiator_only_diffusion_mode: bool,
    /// Peer sharing configuration (available from protocol v11+).
    pub peer_sharing: Option<u8>,
    /// Whether this is a query-only connection (available from protocol v11+).
    pub query: Option<bool>,
}

impl VersionData {
    /// Creates new version data with the given parameters.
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
        let (peer_sharing, query) = match len {
            Some(n) if n >= 4 => {
                let peer_sharing = Some(d.u8()?);
                let query = Some(d.bool()?);
                skip_array_rest(d, len, 4)?;
                (peer_sharing, query)
            }
            _ => (None, None),
        };

        Ok(Self {
            network_magic,
            initiator_only_diffusion_mode,
            peer_sharing,
            query,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::minicbor;

    #[test]
    fn decodes_five_field_version_data_and_consumes_all_bytes() {
        for (bytes, expected_initiator_only, expected_peer_sharing, expected_query) in [
            ([0x85, 0x18, 0xa4, 0xf4, 0x01, 0xf4, 0xf4], false, 1, false),
            ([0x85, 0x18, 0xa4, 0xf4, 0x00, 0xf5, 0xf4], false, 0, true),
            ([0x85, 0x18, 0xa4, 0xf5, 0x01, 0xf4, 0xf5], true, 1, false),
        ] {
            let mut decoder = Decoder::new(&bytes);

            let data: VersionData = decoder.decode().unwrap();

            assert_eq!(
                data,
                VersionData::new(
                    164,
                    expected_initiator_only,
                    Some(expected_peer_sharing),
                    Some(expected_query),
                )
            );
            assert_eq!(decoder.position(), bytes.len());
        }
    }

    #[test]
    fn refuses_malformed_five_field_version_data() {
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
                Decoder::new(bytes).decode::<VersionData>().is_err(),
                "{bytes:02x?}"
            );
        }
    }

    #[test]
    fn decodes_two_field_version_data() {
        let bytes = [0x82, 0x18, 0xa4, 0xf5];
        let mut decoder = Decoder::new(&bytes);

        let data: VersionData = decoder.decode().unwrap();

        assert_eq!(data, VersionData::new(164, true, None, None));
        assert_eq!(decoder.position(), bytes.len());
    }

    const PREPROD_MAGIC: u64 = 1;

    /// CBOR of a v7..v10 entry for `PREPROD_MAGIC`, written by hand:
    /// `[magic, initiator_only]`.
    const TWO_FIELDS: [u8; 3] = [0x82, 0x01, 0xf5];

    /// CBOR of a v11+ entry for `PREPROD_MAGIC` as the tables build it, written
    /// by hand: `[magic, initiator_only = true, peer_sharing = 0, query = false]`.
    const FOUR_FIELDS: [u8; 5] = [0x84, 0x01, 0xf5, 0x00, 0xf4];

    /// A table's CBOR, written by hand: a map from each version to its entry.
    fn table_bytes(entries: &[(u8, &[u8])]) -> Vec<u8> {
        let mut bytes = vec![0xa0 + entries.len() as u8];
        for (version, entry) in entries {
            bytes.push(*version);
            bytes.extend_from_slice(entry);
        }
        bytes
    }

    fn every_table(magic: u64) -> Vec<(&'static str, VersionTable)> {
        vec![
            ("v7_to_v10", VersionTable::v7_to_v10(magic)),
            ("v7_and_above", VersionTable::v7_and_above(magic)),
            (
                "v7_and_above_with_query",
                VersionTable::v7_and_above_with_query(magic, true),
            ),
            ("v11_and_above", VersionTable::v11_and_above(magic)),
            (
                "v11_and_above_with_query",
                VersionTable::v11_and_above_with_query(magic, true),
            ),
            ("v15_and_above", VersionTable::v15_and_above(magic)),
            (
                "v15_and_above_with_query",
                VersionTable::v15_and_above_with_query(magic, true),
            ),
        ]
    }

    #[test]
    fn four_field_entry_with_distinct_flags_roundtrips() {
        // initiator_only = true, peer_sharing = 1, query = false: `query`
        // differs from both neighbours, so swapping it with either one fails.
        let bytes = [0x84, 0x01, 0xf5, 0x01, 0xf4];

        let data: VersionData = minicbor::decode(&bytes).unwrap();
        assert_eq!(
            data,
            VersionData::new(PREPROD_MAGIC, true, Some(1), Some(false))
        );
        assert_eq!(minicbor::to_vec(&data).unwrap(), bytes);
    }

    #[test]
    fn v7_and_above_bytes() {
        let mut entries: Vec<(u8, &[u8])> = vec![
            (0x07, &TWO_FIELDS),
            (0x08, &TWO_FIELDS),
            (0x09, &TWO_FIELDS),
            (0x0a, &TWO_FIELDS),
            (0x0b, &FOUR_FIELDS),
            (0x0c, &FOUR_FIELDS),
            (0x0d, &FOUR_FIELDS),
            (0x0e, &FOUR_FIELDS),
            (0x0f, &FOUR_FIELDS),
        ];
        if cfg!(feature = "dijkstra") {
            entries.push((0x10, &FOUR_FIELDS));
        }
        let expected = table_bytes(&entries);

        let table = VersionTable::v7_and_above(PREPROD_MAGIC);
        assert_eq!(minicbor::to_vec(&table).unwrap(), expected);
        assert_eq!(minicbor::decode::<VersionTable>(&expected).unwrap(), table);
    }

    #[cfg(not(feature = "dijkstra"))]
    #[test]
    fn no_default_table_proposes_v16() {
        for (name, table) in every_table(PREPROD_MAGIC) {
            assert!(!table.values.contains_key(&PROTOCOL_V16), "{name}");
        }
    }

    #[cfg(feature = "dijkstra")]
    #[test]
    fn v16_entry_has_four_fields() {
        let bytes = table_bytes(&[(0x10, &FOUR_FIELDS)]);

        let table: VersionTable = minicbor::decode(&bytes).unwrap();
        assert_eq!(
            table.values[&PROTOCOL_V16],
            VersionData::new(
                PREPROD_MAGIC,
                true,
                Some(PEER_SHARING_DISABLED),
                Some(false)
            )
        );
        assert_eq!(minicbor::to_vec(&table).unwrap(), bytes);
    }

    #[cfg(feature = "dijkstra")]
    #[test]
    fn every_v16_entry_encodes_as_four_items() {
        for (name, table) in every_table(PREPROD_MAGIC) {
            if name == "v7_to_v10" {
                continue;
            }
            let v16 = &table.values[&PROTOCOL_V16];
            let bytes = minicbor::to_vec(v16).unwrap();
            assert_eq!(bytes[0], 0x84, "{name}");
            assert_eq!(v16, &table.values[&PROTOCOL_V15], "{name}");
        }
    }
}
