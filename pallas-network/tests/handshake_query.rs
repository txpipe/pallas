//! A server facade answers a query-mode handshake with its version table
//! (`MsgQueryReply`) and ends the handshake, as the Haskell node does, instead
//! of accepting a version.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use pallas_network::facades::{DEFAULT_HANDSHAKE_TIMEOUT, Error, PeerClient, PeerServer};
use pallas_network::miniprotocols::{MAINNET_MAGIC, handshake};
use tokio::net::TcpListener;

/// How long the client and the server get to finish together.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// The magic of a network the servers here are not on.
const OTHER_MAGIC: u64 = 1;

/// Run `PeerClient::handshake_query` with `magic` against a `PeerServer` on
/// mainnet, and return both results.
async fn query_peer_server(
    magic: u64,
) -> (
    Result<handshake::n2n::VersionTable, Error>,
    Result<PeerServer, Error>,
) {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        PeerServer::accept_with_timeout(&listener, MAINNET_MAGIC, DEFAULT_HANDSHAKE_TIMEOUT).await
    });

    let reply = tokio::time::timeout(QUERY_TIMEOUT, PeerClient::handshake_query(addr, magic))
        .await
        .expect("query timed out");
    let server = tokio::time::timeout(QUERY_TIMEOUT, server)
        .await
        .expect("server timed out")
        .unwrap();

    (reply, server)
}

#[tokio::test]
async fn peer_server_answers_a_query_with_its_version_table() {
    let (reply, server) = query_peer_server(MAINNET_MAGIC).await;

    let table = reply.expect("expected a query reply");
    assert_eq!(
        table.values,
        handshake::n2n::VersionTable::v7_and_above(MAINNET_MAGIC).values,
    );

    // A query ends the handshake without a connection to run.
    match server {
        Err(Error::IncompatibleVersion) => {}
        Err(other) => panic!("expected IncompatibleVersion, got {other:?}"),
        Ok(server) => {
            let accepted = server.accepted_version().cloned();
            server.abort().await;
            panic!("expected no connection, got one on {accepted:?}");
        }
    }
}

/// A query is answered only once a version is agreed: a query for another
/// network is refused, as any other proposal for it is.
#[tokio::test]
async fn peer_server_refuses_a_query_for_another_network() {
    let (reply, server) = query_peer_server(OTHER_MAGIC).await;

    assert!(
        matches!(reply, Err(Error::IncompatibleVersion)),
        "expected a refusal, got {reply:?}",
    );
    assert!(
        matches!(server, Err(Error::IncompatibleVersion)),
        "expected a refusal, got {:?}",
        server.as_ref().map(|s| s.accepted_version()),
    );
}

/// Both ends of a low-level query handshake finish in `State::Done`.
#[tokio::test]
async fn a_query_handshake_leaves_both_agents_done() {
    use pallas_network::multiplexer::{Bearer, Plexer};

    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let ours = handshake::n2n::VersionTable::v7_and_above(MAINNET_MAGIC);
    let supported = ours.values.clone();
    // The server keeps the connection open until the client has read the reply.
    let (read_tx, read_rx) = tokio::sync::oneshot::channel::<()>();

    let server = tokio::spawn(async move {
        let (bearer, _) = Bearer::accept_tcp(&listener).await.unwrap();
        let mut plexer = Plexer::new(bearer);
        let mut server_hs = handshake::N2NServer::new(plexer.subscribe_server(0));
        let plexer = plexer.spawn();

        let accepted = server_hs.handshake_negotiated(ours).await.unwrap();
        let state_after = format!("{:?}", server_hs.state());
        let _ = read_rx.await;
        plexer.abort().await;
        (accepted, server_hs.is_done(), state_after)
    });

    let bearer = Bearer::connect_tcp(addr).await.unwrap();
    let mut plexer = Plexer::new(bearer);
    let mut client_hs = handshake::N2NClient::new(plexer.subscribe_client(0));
    let plexer = plexer.spawn();

    let query = handshake::n2n::VersionTable::v7_and_above_with_query(MAINNET_MAGIC, true);
    let confirmation = tokio::time::timeout(QUERY_TIMEOUT, client_hs.handshake(query))
        .await
        .expect("query timed out")
        .unwrap();
    read_tx.send(()).unwrap();
    let (accepted, server_done, server_state) = tokio::time::timeout(QUERY_TIMEOUT, server)
        .await
        .expect("server timed out")
        .unwrap();
    plexer.abort().await;

    match confirmation {
        handshake::Confirmation::QueryReply(table) => assert_eq!(table.values, supported),
        other => panic!("expected a query reply, got {other:?}"),
    }
    assert!(client_hs.is_done(), "client in {:?}", client_hs.state());
    assert_eq!(accepted, None);
    assert!(server_done, "server in {server_state}");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use pallas_network::facades::{NodeClient, NodeServer};
    use pallas_network::multiplexer::Bearer;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn node_server_answers_a_query_with_its_version_table() {
        let path = std::env::temp_dir().join(format!(
            "pallas-{}-handshake-query-node.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = tokio::spawn(async move {
            NodeServer::accept_with_timeout(&listener, MAINNET_MAGIC, DEFAULT_HANDSHAKE_TIMEOUT)
                .await
        });

        let bearer = Bearer::connect_unix(&path).await.unwrap();
        let reply = tokio::time::timeout(
            QUERY_TIMEOUT,
            NodeClient::handshake_query(bearer, MAINNET_MAGIC),
        )
        .await
        .expect("query timed out");
        let server = tokio::time::timeout(QUERY_TIMEOUT, server)
            .await
            .expect("server timed out")
            .unwrap();
        let _ = std::fs::remove_file(&path);

        let table = reply.expect("expected a query reply");
        assert_eq!(
            table.values,
            handshake::n2c::VersionTable::v10_and_above(MAINNET_MAGIC).values,
        );

        match server {
            Err(Error::IncompatibleVersion) => {}
            Err(other) => panic!("expected IncompatibleVersion, got {other:?}"),
            Ok(server) => {
                server.abort().await;
                panic!("expected no connection after a query");
            }
        }
    }
}
