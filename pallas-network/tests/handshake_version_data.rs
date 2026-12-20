//! Node-to-node handshake query replies with a five-field version 17 entry.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use pallas_network::facades::PeerClient;
use pallas_network::miniprotocols::handshake::{Message, VersionTable, n2n};
use pallas_network::multiplexer::Header;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Network magic of the Leios testnet relay.
const LEIOS_RELAY_MAGIC: u64 = 164;

/// `MsgQueryReply` with four-field versions 14 to 16 and a five-field version 17.
const LEIOS_RELAY_QUERY_REPLY: &str =
    "8203a40e8418a4f401f40f8418a4f401f4108418a4f401f4118518a4f401f4f4";

/// Protocol id of a handshake segment sent by the responder.
const HANDSHAKE_RESPONSE: u16 = 0x8000;

/// Timeout for the handshake exchange.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

async fn serve_query_reply(mut stream: TcpStream, payload: &[u8]) -> TcpStream {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).await.unwrap();
    let header = Header::from(&header[..]);
    let mut proposal = vec![0u8; header.payload_len as usize];
    stream.read_exact(&mut proposal).await.unwrap();

    let Message::Propose(versions) =
        pallas_codec::minicbor::decode::<Message<n2n::VersionData>>(&proposal).unwrap()
    else {
        panic!("the client should propose versions");
    };
    let queries: Vec<_> = versions
        .values
        .values()
        .filter_map(|data| data.query)
        .collect();
    assert!(!queries.is_empty(), "the proposal should carry query flags");
    assert!(
        queries.iter().all(|query| *query),
        "the proposal should ask for query mode"
    );

    let reply_header: [u8; 8] = Header {
        protocol: HANDSHAKE_RESPONSE,
        timestamp: 0,
        payload_len: payload.len() as u16,
    }
    .into();
    stream.write_all(&reply_header).await.unwrap();
    stream.write_all(payload).await.unwrap();

    stream
}

async fn query_recorded_reply() -> VersionTable<n2n::ExtendedVersionData> {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let payload = hex::decode(LEIOS_RELAY_QUERY_REPLY).unwrap();

    let (result, stream) = tokio::time::timeout(CALL_TIMEOUT, async {
        tokio::join!(
            PeerClient::handshake_query_extended(addr, LEIOS_RELAY_MAGIC),
            async {
                let (stream, _) = listener.accept().await.unwrap();
                serve_query_reply(stream, &payload).await
            }
        )
    })
    .await
    .expect("the client query does not return after the reply");

    drop(stream);
    result.expect("the query should decode the recorded query reply")
}

#[tokio::test]
async fn extended_query_reply_decodes_five_field_version_17_data() {
    let table = query_recorded_reply().await;

    assert_eq!(
        table.values.get(&17),
        Some(&n2n::ExtendedVersionData(n2n::VersionData::new(
            LEIOS_RELAY_MAGIC,
            false,
            Some(1),
            Some(false),
        )))
    );
}

#[tokio::test]
async fn extended_query_reply_decodes_four_field_versions_14_to_16() {
    let table = query_recorded_reply().await;
    let expected = n2n::ExtendedVersionData(n2n::VersionData::new(
        LEIOS_RELAY_MAGIC,
        false,
        Some(1),
        Some(false),
    ));

    for version in [14, 15, 16] {
        assert_eq!(
            table.values.get(&version),
            Some(&expected),
            "version {version}"
        );
    }
}
