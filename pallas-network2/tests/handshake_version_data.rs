//! Node-to-node handshake query replies with a five-field version 17 entry.

use std::time::Duration;

use futures::StreamExt;
use pallas_network2::behavior::AnyMessage;
use pallas_network2::interface::TcpInterface;
use pallas_network2::protocol::handshake;
use pallas_network2::{Interface, InterfaceCommand, InterfaceEvent, PeerId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Network magic of the Leios testnet relay.
const LEIOS_RELAY_MAGIC: u64 = 164;

/// `MsgQueryReply` with four-field versions 14 to 16 and a five-field version 17.
const LEIOS_RELAY_QUERY_REPLY: &str =
    "8203a40e8418a4f401f40f8418a4f401f4108418a4f401f4118518a4f401f4f4";

/// Protocol id of a handshake segment sent by the responder.
const HANDSHAKE_RESPONSE: u16 = handshake::CHANNEL_ID | 0x8000;

/// Timeout for the handshake exchange.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

fn responder_segment(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0];
    out.extend(HANDSHAKE_RESPONSE.to_be_bytes());
    out.extend((payload.len() as u16).to_be_bytes());
    out.extend(payload);
    out
}

async fn query_recorded_reply() -> handshake::n2n::VersionTable {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = PeerId {
        host: addr.ip().to_string(),
        port: addr.port(),
    };
    let payload = hex::decode(LEIOS_RELAY_QUERY_REPLY).unwrap();

    let remote = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).await.unwrap();
        let len = u16::from_be_bytes([header[6], header[7]]) as usize;
        let mut proposal = vec![0u8; len];
        stream.read_exact(&mut proposal).await.unwrap();

        let seg = responder_segment(&payload);
        stream.write_all(&seg).await.unwrap();
        stream
    });

    let mut interface = TcpInterface::<AnyMessage>::new();
    interface.dispatch(InterfaceCommand::Connect(peer.clone()));

    let table = tokio::time::timeout(CALL_TIMEOUT, async {
        loop {
            match interface.next().await {
                Some(InterfaceEvent::Connected(pid)) => {
                    assert_eq!(pid, peer);
                    let versions = handshake::n2n::VersionTable::v7_and_above_with_query(
                        LEIOS_RELAY_MAGIC,
                        true,
                    );
                    interface.dispatch(InterfaceCommand::Send(
                        pid,
                        AnyMessage::Handshake(handshake::Message::Propose(versions)),
                    ));
                }
                Some(InterfaceEvent::Sent(..)) | Some(InterfaceEvent::Idle) => continue,
                Some(InterfaceEvent::Recv(_, msgs)) if msgs.is_empty() => continue,
                Some(InterfaceEvent::Recv(_, mut msgs)) => {
                    assert_eq!(msgs.len(), 1);
                    match msgs.pop().unwrap() {
                        AnyMessage::Handshake(handshake::Message::QueryReply(table)) => {
                            return table;
                        }
                        other => panic!("expected QueryReply, got {other:?}"),
                    }
                }
                other => panic!("unexpected interface event: {other:?}"),
            }
        }
    })
    .await
    .expect("interface did not deliver the query reply");

    drop(remote.await.unwrap());
    table
}

#[tokio::test]
async fn query_reply_decodes_five_field_version_17_data() {
    let table = query_recorded_reply().await;

    assert_eq!(
        table.values.get(&17),
        Some(&handshake::n2n::VersionData::new(
            LEIOS_RELAY_MAGIC,
            false,
            Some(1),
            Some(false),
        ))
    );
}

#[tokio::test]
async fn query_reply_decodes_four_field_versions_14_to_16() {
    let table = query_recorded_reply().await;
    let expected = handshake::n2n::VersionData::new(LEIOS_RELAY_MAGIC, false, Some(1), Some(false));

    for version in [14, 15, 16] {
        assert_eq!(
            table.values.get(&version),
            Some(&expected),
            "version {version}"
        );
    }
}
