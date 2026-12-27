//! Connect a node to the Cardano **Leios** ("Musashi Dojo") testnet and follow
//! its endorsement layer.
//!
//! Leios (CIP-0164) is an overlay on top of Ouroboros Praos: alongside the
//! normal Praos chain, producers diffuse **Endorser Blocks (EBs)** — compact
//! lists of transaction references — which are then voted on and certified back
//! into a ranking block. Pallas speaks this overlay through two node-to-node
//! mini-protocols that ride the *same* connection as Praos once a Leios-capable
//! handshake version is negotiated:
//!
//! - **leios-notify** (server-push): the relay announces / offers new EBs and
//!   their transactions, and diffuses full votes inline. Surfaced as
//!   [`InitiatorEvent::EbNotification`].
//! - **leios-fetch** (client-pull): we request the EB body or a subset of its
//!   transactions. Surfaced as [`InitiatorEvent::EbFetched`].
//!
//! The only thing that "turns Leios on" is the handshake: we must propose an
//! N2N version `>= LEIOS_MIN_VERSION` (v16) with the testnet's network magic.
//! The default [`InitiatorBehavior`] only proposes a mainnet v13 handshake, so
//! this example swaps in a v16-capable version table.
//!
//! v16 is only proposed with the `dijkstra` feature of `pallas-network2`;
//! without it the peer negotiates at most v15 and no EB is diffused. Run with:
//!
//! ```sh
//! RUST_LOG=info cargo run -p leios-testnet --features pallas-network2/dijkstra
//! ```

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use pallas_codec::minicbor::{Decoder, data::Type};
use pallas_network2::{
    Manager, PeerId,
    behavior::{
        AnyMessage,
        initiator::{
            Config as HandshakeConfig, HandshakeBehavior, InitiatorBehavior, InitiatorCommand,
            InitiatorEvent,
        },
    },
    interface::TcpInterface,
    protocol::{
        EbId, Point,
        handshake::n2n::{LEIOS_MIN_VERSION, VersionTable},
        leiosfetch, leiosnotify,
    },
};
use tokio::{select, time::Interval};

/// Public bootstrap relay for the Leios "Musashi Dojo" testnet.
///
/// This is a throwaway, continuously-resetting devnet — if the connection is
/// refused, check <https://leios.cardano-scaling.org/docs/testnet/getting-started/>
/// for the current relay address and network magic.
const LEIOS_RELAY: &str = "leios-node.play.dev.cardano.org:3001";

/// Network magic for the Leios testnet (a nod to CIP-0164).
const LEIOS_TESTNET_MAGIC: u64 = 164;

/// Fewest bytes an entry of an EB body takes, 34 for the transaction hash and 1
/// for the size.
const MIN_ENTRY_SIZE: usize = 35;

/// Returns the points chain sync intersects at, the relay's tip first and then
/// origin, which every chain holds.
fn sync_start(tip: Point) -> Vec<Point> {
    vec![tip, Point::Origin]
}

/// Returns a behavior that proposes v11 to v16 with the testnet magic.
fn leios_behavior() -> InitiatorBehavior {
    // The default behavior only proposes a mainnet v13 handshake, which does
    // not carry the Leios overlay. Swap in a version table that proposes
    // v11..=v16 with the testnet magic so the peer can negotiate v16 and
    // enable leios-notify / leios-fetch. The rest of the behavior (chain-sync,
    // block-fetch, keepalive, ...) is left at its defaults.
    InitiatorBehavior {
        handshake: HandshakeBehavior::new(HandshakeConfig {
            supported_version: VersionTable::v11_and_above_with_query(LEIOS_TESTNET_MAGIC, false),
        }),
        ..Default::default()
    }
}

/// Returns the tip of the relay's chain, from its answer to an intersection at
/// origin on a connection of its own.
async fn relay_tip(peer: PeerId) -> Point {
    let mut network = Manager::new(TcpInterface::new(), leios_behavior());
    network.execute(InitiatorCommand::IncludePeer(peer));
    network.execute(InitiatorCommand::StartSync(vec![Point::Origin]));
    let mut housekeeping = tokio::time::interval(Duration::from_secs(3));

    loop {
        select! {
            _ = housekeeping.tick() => {
                network.execute(InitiatorCommand::Housekeeping);
            }
            evt = network.poll_next() => {
                if let Some(tip) = evt.and_then(intersection_tip) {
                    return tip;
                }
            }
        }
    }
}

/// Returns the tip of the relay's chain from its answer to an intersection.
fn intersection_tip(event: InitiatorEvent) -> Option<Point> {
    match event {
        InitiatorEvent::IntersectionFound(_, _, tip) => Some(tip.0),
        _ => None,
    }
}

/// Transaction counts of fetched EB bodies and the transaction offers that
/// arrived before their EB's body.
#[derive(Default)]
struct TxRequests {
    counts: HashMap<EbId, usize>,
    early_offers: HashSet<EbId>,
}

impl TxRequests {
    /// Records an EB's transaction count and returns it when the EB's
    /// transactions are offered and not yet requested.
    fn counted(&mut self, eb: EbId, n: usize) -> Option<usize> {
        let offered = self.early_offers.remove(&eb);
        self.counts.insert(eb, n);
        Some(n).filter(|n| offered && *n > 0)
    }

    /// Records an offer of an EB's transactions and returns the EB's transaction
    /// count when its body is fetched.
    fn offered(&mut self, eb: EbId) -> Option<usize> {
        match self.counts.get(&eb) {
            Some(n) => Some(*n).filter(|n| *n > 0),
            None => {
                self.early_offers.insert(eb);
                None
            }
        }
    }
}

struct LeiosNode {
    network: Manager<TcpInterface<AnyMessage>, InitiatorBehavior, AnyMessage>,
    housekeeping_interval: Interval,
    tx_requests: TxRequests,
}

impl LeiosNode {
    fn new() -> Self {
        Self {
            network: Manager::new(TcpInterface::new(), leios_behavior()),
            housekeeping_interval: tokio::time::interval(Duration::from_secs(3)),
            tx_requests: TxRequests::default(),
        }
    }

    async fn start_from_tip(&mut self, peer: PeerId) {
        let tip = relay_tip(peer.clone()).await;
        tracing::info!(tip = %fmt_eb(&tip), "relay tip read");

        self.network.execute(InitiatorCommand::IncludePeer(peer));
        // The Leios overlay diffuses EBs over the same connection independently of
        // where we are in chain-sync.
        self.network
            .execute(InitiatorCommand::StartSync(sync_start(tip)));
    }

    async fn tick(&mut self) {
        select! {
            _ = self.housekeeping_interval.tick() => {
                tracing::debug!("housekeeping tick");
                self.network.execute(InitiatorCommand::Housekeeping);
            }
            evt = self.network.poll_next() => {
                if let Some(evt) = evt {
                    for command in handle_event(&mut self.tx_requests, evt) {
                        self.network.execute(command);
                    }
                }
            }
        }
    }

    async fn run_forever(&mut self) {
        loop {
            self.tick().await;
        }
    }
}

/// Returns the commands that answer a network event.
fn handle_event(requests: &mut TxRequests, event: InitiatorEvent) -> Vec<InitiatorCommand> {
    match event {
        InitiatorEvent::PeerInitialized(pid, (version, _data)) => {
            let leios = version >= LEIOS_MIN_VERSION;
            tracing::info!(%pid, version, leios, "peer initialized");
            if !leios {
                tracing::warn!(
                    %pid,
                    version,
                    min = LEIOS_MIN_VERSION,
                    "peer negotiated a pre-Leios version; no EBs will be diffused"
                );
            }
            vec![]
        }

        // --- Praos chain-sync (runs underneath Leios) ---
        InitiatorEvent::IntersectionFound(pid, point, tip) => {
            tracing::info!(%pid, ?point, tip = %fmt_eb(&tip.0), "intersection found");
            vec![InitiatorCommand::ContinueSync(pid)]
        }
        InitiatorEvent::BlockHeaderReceived(pid, header, tip) => {
            tracing::info!(%pid, variant = header.variant, tip_block = tip.1, "header received");
            vec![InitiatorCommand::ContinueSync(pid)]
        }
        InitiatorEvent::RollbackReceived(pid, point, tip) => {
            tracing::warn!(%pid, ?point, tip_block = tip.1, "rollback received");
            vec![InitiatorCommand::ContinueSync(pid)]
        }

        // --- Leios: server-pushed announcements / offers (leios-notify) ---
        InitiatorEvent::EbNotification(pid, notification) => {
            handle_notification(requests, pid, notification)
        }

        // --- Leios: pulled bodies / txs (leios-fetch) ---
        InitiatorEvent::EbFetched(pid, eb, response) => match response {
            leiosfetch::Response::Block(body) => {
                // The EB body is a `{ tx_hash => size }` map; its entry count
                // is the EB's transaction count, which sizes the tx bitmap of
                // the request for the offered transactions.
                let n = eb_tx_count(body.raw_bytes());
                tracing::info!(%pid, eb = %fmt_eb(&eb), bytes = body.raw_bytes().len(), txs = n, "EB body fetched");
                match requests.counted(eb.clone(), n) {
                    Some(n) => vec![fetch_txs(pid, eb, n)],
                    None => vec![],
                }
            }
            leiosfetch::Response::BlockTxs { txs } => {
                let total: usize = txs.iter().map(|tx| tx.raw_bytes().len()).sum();
                tracing::info!(%pid, eb = %fmt_eb(&eb), count = txs.len(), bytes = total, "EB transactions fetched");
                for (i, tx) in txs.iter().enumerate() {
                    tracing::debug!(%pid, index = i, bytes = tx.raw_bytes().len(), "  tx");
                }
                vec![]
            }
        },

        other => {
            tracing::debug!(?other, "unhandled event");
            vec![]
        }
    }
}

/// Returns the commands that answer a leios-notify notification.
fn handle_notification(
    requests: &mut TxRequests,
    pid: PeerId,
    notification: leiosnotify::Notification,
) -> Vec<InitiatorCommand> {
    match notification {
        leiosnotify::Notification::BlockOffer(eb_id, size) => {
            tracing::info!(%pid, eb = %fmt_eb(&eb_id), size, "EB offered → fetching body");
            // Pull the body to learn the EB's tx count; we fetch the txs
            // later, when the peer offers them (`BlockTxsOffer`).
            vec![InitiatorCommand::FetchEb(pid, eb_id)]
        }
        leiosnotify::Notification::BlockAnnouncement(raw) => {
            tracing::info!(%pid, bytes = raw.raw_bytes().len(), "EB announced");
            vec![]
        }
        leiosnotify::Notification::BlockTxsOffer(eb_id) => {
            // The peer signals it holds this EB's transaction closure, so it
            // can serve a BlockTxsRequest. Requesting txs a peer has NOT
            // offered makes the prototype relay reset the connection, so we
            // only fetch once we hold both this offer and the body's tx
            // count, whichever arrives first.
            match requests.offered(eb_id.clone()) {
                Some(n) => vec![fetch_txs(pid, eb_id, n)],
                None => {
                    tracing::info!(%pid, eb = %fmt_eb(&eb_id), "txs offered (body not yet fetched)");
                    vec![]
                }
            }
        }
        leiosnotify::Notification::Votes(votes) => {
            tracing::info!(%pid, count = votes.len(), "votes received");
            vec![]
        }
    }
}

/// Returns the request for every one of an EB's `n` offered transactions.
fn fetch_txs(pid: PeerId, eb_id: EbId, n: usize) -> InitiatorCommand {
    tracing::info!(%pid, eb = %fmt_eb(&eb_id), want = n, "fetching offered txs");
    InitiatorCommand::FetchEbTxs(pid, eb_id, leiosfetch::Bitmaps::all(n))
}

/// Formats an EB reference (`[slot, hash]`) for logging.
fn fmt_eb(eb: &Point) -> String {
    match eb {
        Point::Origin => "origin".to_string(),
        Point::Specific(slot, hash) => format!("{slot}@{}", hex::encode(hash)),
    }
}

/// Counts the transactions in an EB body, the entries of its `{ tx_hash => size }`
/// CBOR map, up to the most that its length can hold.
fn eb_tx_count(body: &[u8]) -> usize {
    let mut d = Decoder::new(body);
    let entries = match d.map() {
        Ok(Some(n)) => n as usize,
        // Indefinite-length map: count key/value pairs until the break marker.
        Ok(None) => {
            let mut n = 0;
            while !matches!(d.datatype(), Ok(Type::Break)) {
                if d.skip().is_err() || d.skip().is_err() {
                    break;
                }
                n += 1;
            }
            n
        }
        Err(_) => 0,
    };
    entries.min(body.len() / MIN_ENTRY_SIZE)
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut node = LeiosNode::new();

    let peer: PeerId = LEIOS_RELAY
        .parse()
        .expect("LEIOS_RELAY should be a valid host:port");

    tracing::info!(
        relay = LEIOS_RELAY,
        magic = LEIOS_TESTNET_MAGIC,
        "connecting to Leios testnet"
    );

    node.start_from_tip(peer).await;

    node.run_forever().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use pallas_codec::minicbor::Encoder;
    use pallas_network2::protocol::{AnyCbor, chainsync::Tip};

    fn eb() -> EbId {
        Point::Specific(7, vec![0xAB; 32])
    }

    fn peer() -> PeerId {
        PeerId {
            host: "relay".to_string(),
            port: 3001,
        }
    }

    fn txs_offer(eb: EbId) -> InitiatorEvent {
        InitiatorEvent::EbNotification(peer(), leiosnotify::Notification::BlockTxsOffer(eb))
    }

    fn fetched_body(eb: EbId, body: Vec<u8>) -> InitiatorEvent {
        InitiatorEvent::EbFetched(
            peer(),
            eb,
            leiosfetch::Response::Block(AnyCbor::from_raw_bytes(body)),
        )
    }

    fn body_of(n: usize) -> Vec<u8> {
        let mut e = Encoder::new(Vec::new());
        e.map(n as u64).unwrap();
        for i in 0..n {
            e.bytes(&[i as u8; 32]).unwrap().u32(100).unwrap();
        }
        e.into_writer()
    }

    fn the_one_request(commands: Vec<InitiatorCommand>) -> (PeerId, EbId, leiosfetch::Bitmaps) {
        match <[InitiatorCommand; 1]>::try_from(commands) {
            Ok([InitiatorCommand::FetchEbTxs(pid, eb, bitmaps)]) => (pid, eb, bitmaps),
            other => panic!("expected one FetchEbTxs, got {other:?}"),
        }
    }

    #[test]
    fn chain_sync_starts_at_the_tip_and_falls_back_to_origin() {
        let tip = Point::Specific(1_000, vec![0xCD; 32]);
        assert_eq!(sync_start(tip.clone()), vec![tip, Point::Origin]);
    }

    #[test]
    fn the_tip_is_read_from_an_intersection_at_origin() {
        let tip = Point::Specific(1_000, vec![0xCD; 32]);
        let event = InitiatorEvent::IntersectionFound(peer(), Point::Origin, Tip(tip.clone(), 40));
        assert_eq!(intersection_tip(event), Some(tip));
    }

    #[test]
    fn a_body_declaring_more_entries_than_it_holds_requests_nothing() {
        let body = vec![0xBB, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        let mut requests = TxRequests::default();
        handle_event(&mut requests, txs_offer(eb()));
        let commands = handle_event(&mut requests, fetched_body(eb(), body));
        assert!(commands.is_empty(), "{commands:?}");
    }

    #[test]
    fn an_indefinite_body_of_two_byte_entries_requests_what_its_length_can_hold() {
        let entries = 64 * usize::from(u16::MAX) + 1;
        let mut body = vec![0xBF];
        body.resize(1 + 2 * entries, 0x00);
        body.push(0xFF);
        let most = body.len() / 35;
        let mut requests = TxRequests::default();
        handle_event(&mut requests, txs_offer(eb()));
        let commands = handle_event(&mut requests, fetched_body(eb(), body));
        assert_eq!(
            the_one_request(commands),
            (peer(), eb(), leiosfetch::Bitmaps::from_indices(0..most))
        );
    }

    #[test]
    fn an_offer_then_a_body_of_100_sends_one_request_for_all_100() {
        let mut requests = TxRequests::default();
        let commands = handle_event(&mut requests, txs_offer(eb()));
        assert!(commands.is_empty(), "{commands:?}");
        let commands = handle_event(&mut requests, fetched_body(eb(), body_of(100)));
        assert_eq!(
            the_one_request(commands),
            (peer(), eb(), leiosfetch::Bitmaps::from_indices(0..100))
        );
    }

    #[test]
    fn a_body_of_100_then_an_offer_sends_one_request_for_all_100() {
        let mut requests = TxRequests::default();
        let commands = handle_event(&mut requests, fetched_body(eb(), body_of(100)));
        assert!(commands.is_empty(), "{commands:?}");
        let commands = handle_event(&mut requests, txs_offer(eb()));
        assert_eq!(
            the_one_request(commands),
            (peer(), eb(), leiosfetch::Bitmaps::from_indices(0..100))
        );
    }

    #[test]
    fn an_offer_before_the_body_requests_nothing() {
        let mut requests = TxRequests::default();
        assert_eq!(requests.offered(eb()), None);
    }

    #[test]
    fn a_body_before_the_offer_requests_nothing() {
        let mut requests = TxRequests::default();
        assert_eq!(requests.counted(eb(), 12), None);
    }

    #[test]
    fn an_empty_body_requests_nothing() {
        let mut requests = TxRequests::default();
        assert_eq!(requests.offered(eb()), None);
        assert_eq!(requests.counted(eb(), 0), None);
        assert_eq!(requests.offered(eb()), None);
    }

    #[test]
    fn an_offer_after_the_body_requests_its_count() {
        let mut requests = TxRequests::default();
        requests.counted(eb(), 12);
        assert_eq!(requests.offered(eb()), Some(12));
    }

    #[test]
    fn a_body_after_the_offer_requests_its_count() {
        let mut requests = TxRequests::default();
        requests.offered(eb());
        assert_eq!(requests.counted(eb(), 12), Some(12));
    }

    #[test]
    fn an_offer_requests_every_transaction_of_a_large_body() {
        let mut requests = TxRequests::default();
        requests.counted(eb(), 1534);
        assert_eq!(requests.offered(eb()), Some(1534));
    }

    #[test]
    fn a_large_body_requests_every_offered_transaction() {
        let mut requests = TxRequests::default();
        requests.offered(eb());
        assert_eq!(requests.counted(eb(), 1534), Some(1534));
    }

    #[test]
    fn a_late_body_requests_once() {
        let mut requests = TxRequests::default();
        requests.offered(eb());
        requests.counted(eb(), 12);
        assert_eq!(requests.counted(eb(), 12), None);
    }

    const W49_BLOCK: &[u8] = include_bytes!("../../../test_data/leios-rc-2026w49/fetch-block.cbor");

    const W49_TXS: &[u8] =
        include_bytes!("../../../test_data/leios-rc-2026w49/fetch-block-txs.cbor");

    #[test]
    fn an_offer_before_a_recorded_block_requests_every_delivered_transaction() {
        use pallas_codec::minicbor;
        use pallas_codec::utils::{Bytes, KeyValuePairs, TagWrap};
        use pallas_crypto::hash::{Hash, Hasher};

        let (_, body): (u16, TagWrap<Bytes, 24>) = minicbor::decode(W49_BLOCK).unwrap();
        let (_, txs): (u16, Vec<TagWrap<Bytes, 24>>) = minicbor::decode(W49_TXS).unwrap();
        let references: KeyValuePairs<Hash<32>, u32> = minicbor::decode(&body).unwrap();
        let delivered: Vec<usize> = txs
            .iter()
            .map(|tx| {
                let id = Hasher::<256>::hash(tx);
                references
                    .iter()
                    .position(|(reference, _)| *reference == id)
                    .expect("each delivered transaction is one of the block's")
            })
            .collect();
        assert_eq!(
            delivered.last(),
            Some(&(references.len() - 1)),
            "fixture precondition"
        );

        let eb = Point::Specific(765082, Hasher::<256>::hash(&body).to_vec());
        let mut requests = TxRequests::default();
        assert_eq!(requests.offered(eb.clone()), None);
        assert_eq!(
            requests.counted(eb, eb_tx_count(&body)),
            Some(references.len())
        );
    }

    #[test]
    fn an_offer_then_the_recorded_block_sends_one_request_for_all_1349() {
        use pallas_codec::minicbor;
        use pallas_codec::utils::{Bytes, KeyValuePairs, TagWrap};
        use pallas_crypto::hash::{Hash, Hasher};

        let (_, body): (u16, TagWrap<Bytes, 24>) = minicbor::decode(W49_BLOCK).unwrap();
        let references: KeyValuePairs<Hash<32>, u32> = minicbor::decode(&body).unwrap();
        assert_eq!(references.len(), 1349, "fixture precondition");

        let eb = Point::Specific(765082, Hasher::<256>::hash(&body).to_vec());
        let mut requests = TxRequests::default();
        let commands = handle_event(&mut requests, txs_offer(eb.clone()));
        assert!(commands.is_empty(), "{commands:?}");
        let commands = handle_event(&mut requests, fetched_body(eb.clone(), body.to_vec()));
        assert_eq!(
            the_one_request(commands),
            (peer(), eb, leiosfetch::Bitmaps::from_indices(0..1349))
        );
    }

    #[tokio::test]
    async fn the_tip_from_the_first_connection_starts_chain_sync_on_the_second() {
        use pallas_network2::behavior::responder::{
            ResponderBehavior, ResponderCommand, ResponderEvent,
            handshake::{HandshakeResponder, HandshakeResponderConfig},
        };
        use pallas_network2::interface::TcpListenerInterface;
        use tokio::net::TcpListener;
        use tokio::sync::mpsc;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = PeerId {
            host: addr.ip().to_string(),
            port: addr.port(),
        };
        let expected_tip = Point::Specific(1_000, vec![0xCD; 32]);
        let tip = Tip(expected_tip.clone(), 40);
        let (tx, mut rx) = mpsc::unbounded_channel();

        let responder = tokio::spawn(async move {
            let behavior = ResponderBehavior {
                handshake: HandshakeResponder::new(HandshakeResponderConfig {
                    supported_version: VersionTable::v11_and_above_with_query(
                        LEIOS_TESTNET_MAGIC,
                        false,
                    ),
                }),
                ..Default::default()
            };
            let mut manager = Manager::new(TcpListenerInterface::new(listener), behavior);

            loop {
                let Some(event) = manager.poll_next().await else {
                    continue;
                };
                match event {
                    ResponderEvent::PeerInitialized(..) => {
                        manager.execute(ResponderCommand::Housekeeping);
                    }
                    ResponderEvent::IntersectionRequested(pid, points) => {
                        let _ = tx.send(points.clone());
                        let found = points.first().cloned().unwrap_or(Point::Origin);
                        manager.execute(ResponderCommand::ProvideIntersection(
                            pid,
                            found,
                            tip.clone(),
                        ));
                    }
                    _ => {}
                }
            }
        });

        let (first, second) = tokio::time::timeout(Duration::from_secs(20), async {
            let mut node = LeiosNode::new();
            node.start_from_tip(peer).await;
            let first = rx.recv().await.expect("first intersection request");
            let second = loop {
                select! {
                    _ = node.tick() => {}
                    points = rx.recv() => break points.expect("second intersection request"),
                }
            };
            (first, second)
        })
        .await
        .expect("both connections should request intersections");

        responder.abort();

        assert_eq!(first, vec![Point::Origin]);
        assert_eq!(second, vec![expected_tip, Point::Origin]);
    }
}
