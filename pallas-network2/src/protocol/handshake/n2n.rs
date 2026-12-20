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

const PEER_SHARING_DISABLED: u8 = 0;

/// Minimum N2N protocol version that carries the Leios overlay (the Dijkstra-era
/// version 15). When a connection negotiates this version or higher, the
/// leios-notify / leios-fetch mini-protocols are available. The version data
/// shape is unchanged from v13/v14.
pub const LEIOS_MIN_VERSION: u64 = PROTOCOL_V15;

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
}
