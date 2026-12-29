#![cfg(feature = "dijkstra")]

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use pallas_codec::minicbor;
use pallas_codec::utils::KeyValuePairs;
use pallas_crypto::hash::{Hash, Hasher};
use pallas_network::facades::{
    DEFAULT_HANDSHAKE_TIMEOUT, Error as FacadeError, LeiosPeerClient, PeerClient, PeerServer,
};
use pallas_network::miniprotocols::handshake::n2n;
use pallas_network::miniprotocols::leiosfetch::{
    Bitmaps, Client, ClientError, ClientRequest, Message, Server, ServerError, State,
};
use pallas_network::miniprotocols::{MAINNET_MAGIC, PROTOCOL_N2N_LEIOS_FETCH, Point};
use pallas_network::multiplexer::{
    AgentChannel, Bearer, MAX_SEGMENT_PAYLOAD_LENGTH, Plexer, RunningPlexer,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpListener;

const W49_BLOCK: &[u8] = include_bytes!("../../test_data/leios-rc-2026w49/fetch-block.cbor");
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const OPEN_WINDOW: Duration = Duration::from_millis(300);

struct Link {
    _client: RunningPlexer,
    _server: RunningPlexer,
}

async fn loopback(protocol: u16) -> (AgentChannel, AgentChannel, Link) {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let (initiator, responder) =
        tokio::join!(Bearer::connect_tcp(addr), Bearer::accept_tcp(&listener));
    let mut client_plexer = Plexer::new(initiator.unwrap());
    let mut server_plexer = Plexer::new(responder.unwrap().0);

    let client_channel = client_plexer.subscribe_client(protocol);
    let server_channel = server_plexer.subscribe_server(protocol);

    let link = Link {
        _client: client_plexer.spawn(),
        _server: server_plexer.spawn(),
    };

    (client_channel, server_channel, link)
}

fn sample_point() -> Point {
    Point::Specific(765_082, vec![0xab; 32])
}

async fn until_closed<S: AsyncRead + Unpin>(stream: &mut S) {
    let mut buf = [0u8; 1024];
    while let Ok(n) = stream.read(&mut buf).await {
        if n == 0 {
            break;
        }
    }
}

async fn assert_closed<S: AsyncRead + Unpin>(stream: &mut S, before: usize) {
    let tasks = tokio::runtime::Handle::current().metrics();
    tokio::time::timeout(CLOSE_TIMEOUT, until_closed(stream))
        .await
        .expect("the client keeps the connection open");

    tokio::time::timeout(CLOSE_TIMEOUT, async {
        while tasks.num_alive_tasks() > before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a task of the connection outlives the client");
}

#[tokio::test]
async fn client_and_server_block_txs_and_done_roundtrip() {
    let (client_ch, server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
    let mut client = Client::new(client_ch);
    let mut server = Server::new(server_ch);

    let point = sample_point();
    // Deliberately non-canonical / unparsed bytes to verify verbatim passthrough.
    let raw_eb = vec![0x01, 0x02, 0xff, 0xfe];
    let raw_txs = vec![vec![0xa1, 0x00, 0x01], vec![0x9f, 0x02, 0xff]];
    let bitmaps = Bitmaps::from_indices([0, 2, 65]);

    let (client_res, server_res) = tokio::join!(
        async {
            assert!(client.has_agency());
            assert_eq!(client.state(), &State::Idle);
            assert!(!client.is_done());

            let eb = client.fetch_block(point.clone()).await.unwrap();
            assert_eq!(eb, raw_eb);
            assert_eq!(client.state(), &State::Idle);

            let txs = client
                .fetch_block_txs(point.clone(), bitmaps.clone())
                .await
                .unwrap();
            assert_eq!(txs, raw_txs);
            assert_eq!(client.state(), &State::Idle);

            client.send_done().await.unwrap();
            assert!(client.is_done());
            assert!(!client.has_agency());
        },
        async {
            assert!(!server.has_agency());
            assert_eq!(server.state(), &State::Idle);
            assert!(!server.is_done());

            let req = server.recv_while_idle().await.unwrap();
            assert_eq!(req, Some(ClientRequest::Block(point.clone())));
            assert_eq!(server.state(), &State::AwaitingBlock);
            assert!(server.has_agency());

            server.send_block(raw_eb.clone()).await.unwrap();
            assert_eq!(server.state(), &State::Idle);

            let req = server.recv_while_idle().await.unwrap();
            assert_eq!(
                req,
                Some(ClientRequest::BlockTxs(point.clone(), bitmaps.clone()))
            );
            assert_eq!(server.state(), &State::AwaitingBlockTxs);
            assert!(server.has_agency());

            server.send_block_txs(raw_txs.clone()).await.unwrap();
            assert_eq!(server.state(), &State::Idle);

            let req = server.recv_while_idle().await.unwrap();
            assert_eq!(req, None);
            assert!(server.is_done());
            assert!(!server.has_agency());
        },
    );

    let _ = (client_res, server_res);
}

#[tokio::test]
async fn client_refuses_send_without_agency_and_wrong_reply_kind() {
    let point = sample_point();
    let bitmaps = Bitmaps::all(1);

    // Receiving while Idle is refused with AgencyIsOurs.
    {
        let (client_ch, _server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
        let mut client = Client::new(client_ch);
        assert!(matches!(
            client.recv_block().await,
            Err(ClientError::AgencyIsOurs)
        ));
        assert!(matches!(
            client.recv_block_txs().await,
            Err(ClientError::AgencyIsOurs)
        ));
    }

    // Sending while awaiting Block is refused, and a BlockTxs reply is InvalidInbound.
    {
        let (client_ch, mut peer_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
        let mut client = Client::new(client_ch);

        client.send_block_request(point.clone()).await.unwrap();
        assert_eq!(client.state(), &State::AwaitingBlock);

        assert!(matches!(
            client.send_block_request(point.clone()).await,
            Err(ClientError::AgencyIsTheirs)
        ));
        assert!(matches!(
            client
                .send_block_txs_request(point.clone(), bitmaps.clone())
                .await,
            Err(ClientError::AgencyIsTheirs)
        ));
        assert!(matches!(
            client.fetch_block(point.clone()).await,
            Err(ClientError::AgencyIsTheirs)
        ));
        assert!(matches!(
            client.fetch_block_txs(point.clone(), bitmaps.clone()).await,
            Err(ClientError::AgencyIsTheirs)
        ));
        assert!(matches!(
            client.send_done().await,
            Err(ClientError::AgencyIsTheirs)
        ));

        let wrong_reply = minicbor::to_vec(Message::BlockTxs(vec![vec![0x01]])).unwrap();
        peer_ch.enqueue_chunk(wrong_reply).await.unwrap();
        assert!(matches!(
            client.recv_block().await,
            Err(ClientError::InvalidInbound)
        ));
        assert_eq!(client.state(), &State::AwaitingBlock);
    }

    // Sending while awaiting BlockTxs is refused, and a Block reply is InvalidInbound.
    {
        let (client_ch, mut peer_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
        let mut client = Client::new(client_ch);

        client
            .send_block_txs_request(point.clone(), bitmaps.clone())
            .await
            .unwrap();
        assert_eq!(client.state(), &State::AwaitingBlockTxs);

        assert!(matches!(
            client.send_done().await,
            Err(ClientError::AgencyIsTheirs)
        ));

        let wrong_reply = minicbor::to_vec(Message::Block(vec![0x01])).unwrap();
        peer_ch.enqueue_chunk(wrong_reply).await.unwrap();
        assert!(matches!(
            client.recv_block_txs().await,
            Err(ClientError::InvalidInbound)
        ));
        assert_eq!(client.state(), &State::AwaitingBlockTxs);
    }

    // After Done, sending is InvalidOutbound and receiving is InvalidInbound.
    {
        let (client_ch, _server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
        let mut client = Client::new(client_ch);
        client.send_done().await.unwrap();

        assert!(matches!(
            client.send_block_request(point.clone()).await,
            Err(ClientError::InvalidOutbound)
        ));
        assert!(matches!(
            client.recv_block().await,
            Err(ClientError::InvalidInbound)
        ));
    }

    // Server agency and outbound-state checks.
    {
        let (client_ch, server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
        let mut client = Client::new(client_ch);
        let mut server = Server::new(server_ch);

        assert!(matches!(
            server.send_block(vec![]).await,
            Err(ServerError::AgencyIsTheirs)
        ));
        assert!(matches!(
            server.send_block_txs(vec![]).await,
            Err(ServerError::AgencyIsTheirs)
        ));

        client.send_block_request(point.clone()).await.unwrap();
        assert_eq!(
            server.recv_while_idle().await.unwrap(),
            Some(ClientRequest::Block(point.clone()))
        );
        assert!(matches!(
            server.recv_while_idle().await,
            Err(ServerError::AgencyIsOurs)
        ));
        assert!(matches!(
            server.send_block_txs(vec![vec![0x01]]).await,
            Err(ServerError::InvalidOutbound)
        ));
        server.send_block(vec![0x01]).await.unwrap();
        assert_eq!(client.recv_block().await.unwrap(), vec![0x01]);

        client
            .send_block_txs_request(point.clone(), bitmaps)
            .await
            .unwrap();
        assert!(matches!(
            server.recv_while_idle().await.unwrap(),
            Some(ClientRequest::BlockTxs(_, _))
        ));
        assert!(matches!(
            server.send_block(vec![0x01]).await,
            Err(ServerError::InvalidOutbound)
        ));
    }
}

#[tokio::test]
async fn reassembles_multi_segment_w49_endorser_block() {
    let Message::Block(expected_eb) = minicbor::decode(W49_BLOCK).unwrap() else {
        panic!("expected Block fixture");
    };
    let references: KeyValuePairs<Hash<32>, u32> = minicbor::decode(&expected_eb).unwrap();
    assert_eq!(references.len(), 1_349);
    let expected_hash = Hasher::<256>::hash(&expected_eb);
    let point = Point::Specific(765_082, expected_hash.to_vec());

    // Explicitly segment the 49,923-byte w49 fixture into 12 KiB chunks.
    let chunks: Vec<Vec<u8>> = W49_BLOCK.chunks(12_288).map(Vec::from).collect();
    assert!(chunks.len() > 1, "fixture must span multiple segments");

    let (client_ch, mut server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
    let mut client = Client::new(client_ch);

    let (received, _) = tokio::join!(client.fetch_block(point), async {
        // Consume the client's BlockRequest first.
        let _ = server_ch.dequeue_chunk().await.unwrap();
        for chunk in chunks {
            server_ch.enqueue_chunk(chunk).await.unwrap();
        }
    });

    let body = received.unwrap();
    assert_eq!(body, expected_eb);
    assert_eq!(Hasher::<256>::hash(&body), expected_hash);

    // Also exercise Server::send_block chunking across MAX_SEGMENT_PAYLOAD_LENGTH.
    let large_body = vec![0x5a; MAX_SEGMENT_PAYLOAD_LENGTH + 35_000];
    let (client_ch, server_ch, _link) = loopback(PROTOCOL_N2N_LEIOS_FETCH).await;
    let mut client = Client::new(client_ch);
    let mut server = Server::new(server_ch);

    let (received, _) = tokio::join!(client.fetch_block(sample_point()), async {
        let req = server.recv_while_idle().await.unwrap();
        assert!(matches!(req, Some(ClientRequest::Block(_))));
        server.send_block(large_body.clone()).await.unwrap();
    });

    assert_eq!(received.unwrap(), large_body);
}

#[tokio::test]
async fn leios_peer_client_connects_v16_and_talks_to_peer_server() {
    let point = sample_point();
    let eb_bytes = vec![0xde, 0xad, 0xbe, 0xef];
    let tx_bytes = vec![vec![0x84, 0x01, 0x02, 0xf5]];
    let bitmaps = Bitmaps::all(1);

    // Full v16 handshake + leiosfetch exchange via LeiosPeerClient and PeerServer.
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn({
        let point = point.clone();
        let eb_bytes = eb_bytes.clone();
        let tx_bytes = tx_bytes.clone();
        let bitmaps = bitmaps.clone();
        async move {
            let (bearer, _) = Bearer::accept_tcp(&listener).await.unwrap();
            let mut server = PeerServer::new(bearer);

            let proposed = server
                .handshake()
                .receive_proposed_versions()
                .await
                .unwrap();
            assert_eq!(proposed.values.len(), 1);
            assert!(proposed.values.contains_key(&n2n::PROTOCOL_V16));
            let v16_data = proposed.values.get(&n2n::PROTOCOL_V16).unwrap().clone();
            server
                .handshake()
                .accept_version(n2n::PROTOCOL_V16, v16_data)
                .await
                .unwrap();

            let lf = server.leiosfetch();
            assert_eq!(
                lf.recv_while_idle().await.unwrap(),
                Some(ClientRequest::Block(point.clone()))
            );
            lf.send_block(eb_bytes).await.unwrap();

            assert_eq!(
                lf.recv_while_idle().await.unwrap(),
                Some(ClientRequest::BlockTxs(point, bitmaps))
            );
            lf.send_block_txs(tx_bytes).await.unwrap();

            assert_eq!(lf.recv_while_idle().await.unwrap(), None);
            assert!(lf.is_done());

            server.abort().await;
        }
    });

    let mut client = LeiosPeerClient::connect(addr, MAINNET_MAGIC).await.unwrap();
    let _ = client.chainsync();
    let _ = client.blockfetch();

    let lf = client.leiosfetch();
    assert_eq!(lf.fetch_block(point.clone()).await.unwrap(), eb_bytes);
    assert_eq!(lf.fetch_block_txs(point, bitmaps).await.unwrap(), tx_bytes);
    lf.send_done().await.unwrap();
    client.abort().await;

    server_task.await.unwrap();
}

#[tokio::test]
async fn leios_peer_client_refuses_v7_to_v14_server_and_keeps_connection_while_in_use() {
    // Rejects a PeerServer offering only v7..=v14 and leaves no tasks behind.
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let tasks = tokio::runtime::Handle::current().metrics();
    let before = tasks.num_alive_tasks();

    let (client_res, server_res) = tokio::join!(
        LeiosPeerClient::connect(addr, MAINNET_MAGIC),
        PeerServer::accept_with_timeout(&listener, MAINNET_MAGIC, DEFAULT_HANDSHAKE_TIMEOUT),
    );
    assert!(matches!(client_res, Err(FacadeError::IncompatibleVersion)));
    assert!(matches!(server_res, Err(FacadeError::IncompatibleVersion)));
    tokio::time::timeout(CLOSE_TIMEOUT, async {
        while tasks.num_alive_tasks() > before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a task of the refused connection outlives connect");

    // Moving `leiosfetch` out of LeiosPeerClient keeps the connection and keepalive alive.
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let before = tasks.num_alive_tasks();

    let (client, mut stream) = tokio::join!(LeiosPeerClient::connect(addr, MAINNET_MAGIC), async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = stream;
        accept_v16_handshake(&mut stream).await;
        stream
    });
    let client = client.unwrap();
    let leiosfetch = client.leiosfetch;
    drop((
        client.plexer,
        client.keepalive,
        client.chainsync,
        client.blockfetch,
        client.txsubmission,
        client.peersharing,
    ));

    let closed = tokio::time::timeout(OPEN_WINDOW, until_closed(&mut stream)).await;
    assert!(
        closed.is_err(),
        "connection closed while leiosfetch is alive"
    );
    assert_eq!(
        tasks.num_alive_tasks(),
        before + 3,
        "keep-alive loop stopped while leiosfetch is in use"
    );

    drop(leiosfetch);
    assert_closed(&mut stream, before).await;
}

#[tokio::test]
async fn peer_client_still_offers_v7_to_v14_without_v16() {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let (client_res, (server, proposed)) =
        tokio::join!(PeerClient::connect(addr, MAINNET_MAGIC), async {
            let (bearer, _) = Bearer::accept_tcp(&listener).await.unwrap();
            let mut server = PeerServer::new(bearer);
            let proposed = server
                .handshake()
                .receive_proposed_versions()
                .await
                .unwrap();
            let v14 = proposed.values.get(&14).unwrap().clone();
            server.handshake().accept_version(14, v14).await.unwrap();
            (server, proposed)
        });

    for v in 7..=14 {
        assert!(proposed.values.contains_key(&v), "missing version {v}");
    }
    assert!(!proposed.values.contains_key(&n2n::PROTOCOL_V15));
    assert!(!proposed.values.contains_key(&n2n::PROTOCOL_V16));

    client_res.unwrap().abort().await;
    server.abort().await;
}

async fn accept_v16_handshake(stream: &mut tokio::net::TcpStream) {
    use pallas_network::miniprotocols::handshake::Message as HsMessage;
    use pallas_network::multiplexer::Header;
    use tokio::io::AsyncWriteExt;

    let mut header = [0u8; 8];
    stream.read_exact(&mut header).await.unwrap();
    let header = Header::from(&header[..]);
    let mut proposal = vec![0u8; header.payload_len as usize];
    stream.read_exact(&mut proposal).await.unwrap();

    let HsMessage::<n2n::VersionData>::Propose(table) = minicbor::decode(&proposal).unwrap() else {
        panic!("expected Propose");
    };
    assert_eq!(table.values.len(), 1);
    let data = table.values.get(&n2n::PROTOCOL_V16).unwrap().clone();

    let payload = minicbor::to_vec(HsMessage::Accept(n2n::PROTOCOL_V16, data)).unwrap();
    let reply_header: [u8; 8] = Header {
        protocol: 0x8000,
        timestamp: 0,
        payload_len: payload.len() as u16,
    }
    .into();
    stream.write_all(&reply_header).await.unwrap();
    stream.write_all(&payload).await.unwrap();
}
