//! A terminal dashboard for a Leios initiator node observing the chain.
//!
//! Connects to the Cardano **Leios** ("Musashi Dojo") testnet, negotiates the
//! v16 (Leios) handshake, follows Praos chain-sync, and fetches Endorser Blocks
//! over leios-notify / leios-fetch — the same flow as the `leios-testnet`
//! example, but rendered as a live TUI instead of log lines.
//!
//! The screen renders ranking blocks (RBs) and endorser blocks (EBs) as two
//! vertically-aligned swim lanes sharing one column axis: the newest RBs define
//! the columns (newest at the tip, right), and each EB is drawn in the column of
//! the RB it belongs to — so the shared column *is* the connection. Each EB box
//! shows its transaction download and vote accumulation as mini progress bars,
//! with full figures for the selected EB in a detail strip; a log panel sits
//! below. The EB→RB association is a slot heuristic (no on-wire link exists).
//!
//! v16 is only proposed with the `dijkstra` feature of `pallas-network2`;
//! without it the peer negotiates at most v15 and no EB is fetched. Run with:
//!
//! ```sh
//! cargo run -p leios-tui --features pallas-network2/dijkstra
//! ```
//!
//! Keys: `q` quit · `←`/`→` select EB · `f` toggle follow-tip · `c` clear log.

mod dashboard;
mod logbuf;
mod ui;

use std::pin::pin;
use std::time::Duration;

use crossterm::event::{Event, EventStream};
use futures::{FutureExt, Stream, StreamExt};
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
    protocol::{Point, handshake::n2n::VersionTable},
};
use ratatui::{Terminal, backend::Backend};
use tokio::{select, time::Interval};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use dashboard::{Action, Dashboard, fmt_eb};

/// Public bootstrap relay for the Leios "Musashi Dojo" testnet.
const LEIOS_RELAY: &str = "leios-node.play.dev.cardano.org:3001";

/// Network magic for the Leios testnet.
const LEIOS_TESTNET_MAGIC: u64 = 164;

/// Returns the points chain sync intersects at, the relay's tip first and then
/// origin, which every chain holds.
fn sync_start(tip: Point) -> Vec<Point> {
    vec![tip, Point::Origin]
}

/// Returns a behavior that proposes v11 to v16 with the testnet magic, so the
/// peer can negotiate v16 and enable the Leios mini-protocols.
fn leios_behavior() -> InitiatorBehavior {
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

struct LeiosNode {
    network: Manager<TcpInterface<AnyMessage>, InitiatorBehavior, AnyMessage>,
    housekeeping_interval: Interval,
    render_interval: Interval,
    dashboard: Dashboard,
}

impl LeiosNode {
    fn new(dashboard: Dashboard) -> Self {
        Self {
            network: Manager::new(TcpInterface::new(), leios_behavior()),
            housekeeping_interval: tokio::time::interval(Duration::from_secs(3)),
            render_interval: tokio::time::interval(Duration::from_millis(200)),
            dashboard,
        }
    }

    /// Starts chain sync with the relay at its tip.
    fn start_sync(&mut self, relay: PeerId, tip: Point) {
        tracing::info!(tip = %fmt_eb(&tip), "relay tip read");
        self.network.execute(InitiatorCommand::IncludePeer(relay));
        self.network
            .execute(InitiatorCommand::StartSync(sync_start(tip)));
    }

    /// Folds an event into the dashboard and issues any resulting commands.
    fn handle_event(&mut self, event: InitiatorEvent) {
        for action in self.dashboard.apply_event(&event) {
            match action {
                Action::ContinueSync(pid) => {
                    self.network.execute(InitiatorCommand::ContinueSync(pid))
                }
                Action::FetchEb(pid, eb) => {
                    self.network.execute(InitiatorCommand::FetchEb(pid, eb))
                }
                Action::FetchEbTxs(pid, eb, bitmaps) => self
                    .network
                    .execute(InitiatorCommand::FetchEbTxs(pid, eb, bitmaps)),
            }
        }
    }

    /// Draws the dashboard until the user quits, starting chain sync when `tip` is read.
    async fn run<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        mut input: impl Stream<Item = std::io::Result<Event>> + Unpin,
        relay: PeerId,
        tip: impl Future<Output = Point>,
    ) -> std::io::Result<()> {
        let mut tip = pin!(tip.fuse());
        terminal.draw(|f| ui::draw(f, &self.dashboard))?;

        loop {
            select! {
                tip = &mut tip => self.start_sync(relay.clone(), tip),
                _ = self.housekeeping_interval.tick() => {
                    self.network.execute(InitiatorCommand::Housekeeping);
                }
                _ = self.render_interval.tick() => {
                    terminal.draw(|f| ui::draw(f, &self.dashboard))?;
                }
                evt = self.network.poll_next() => {
                    if let Some(evt) = evt {
                        self.handle_event(evt);
                    }
                }
                ev = input.next() => {
                    if let Some(Ok(ev)) = ev
                        && self.dashboard.handle_input(ev)
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let log = logbuf::new_log();
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(logbuf::LogLayer::new(log.clone()))
        .init();

    let dashboard = Dashboard::new(LEIOS_RELAY.to_string(), LEIOS_TESTNET_MAGIC, log);
    let mut node = LeiosNode::new(dashboard);

    let relay: PeerId = LEIOS_RELAY
        .parse()
        .expect("LEIOS_RELAY should be a valid host:port");

    tracing::info!(
        relay = LEIOS_RELAY,
        magic = LEIOS_TESTNET_MAGIC,
        "connecting to Leios testnet"
    );

    let mut terminal = ratatui::init();
    let tip = relay_tip(relay.clone());
    let result = node
        .run(&mut terminal, EventStream::new(), relay, tip)
        .await;
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use futures::stream;
    use pallas_network2::protocol::chainsync::Tip;
    use ratatui::backend::TestBackend;

    #[test]
    fn chain_sync_starts_at_the_tip_and_falls_back_to_origin() {
        let tip = Point::Specific(1_000, vec![0xCD; 32]);
        assert_eq!(sync_start(tip.clone()), vec![tip, Point::Origin]);
    }

    fn relay() -> PeerId {
        PeerId {
            host: "relay".to_string(),
            port: 3001,
        }
    }

    #[test]
    fn the_tip_is_read_from_an_intersection_at_origin() {
        let tip = Point::Specific(1_000, vec![0xCD; 32]);
        let event = InitiatorEvent::IntersectionFound(relay(), Point::Origin, Tip(tip.clone(), 40));
        assert_eq!(intersection_tip(event), Some(tip));
    }

    #[tokio::test]
    async fn the_dashboard_draws_its_log_and_quits_while_the_tip_is_pending() {
        let log = logbuf::new_log();
        log.lock().unwrap().push_back("connection refused".into());
        let mut node = LeiosNode::new(Dashboard::new("relay:3001".into(), 164, log));
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        let quit = stream::iter([Ok(Event::Key(KeyCode::Char('q').into()))]);

        let run = node.run(&mut terminal, quit, relay(), std::future::pending());
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("`q` quits before the tip is read")
            .unwrap();

        let screen = terminal.backend().to_string();
        assert!(screen.contains("connection refused"), "{screen}");
    }

    #[tokio::test]
    async fn the_dashboard_starts_sync_after_the_tip_is_ready_and_quits_on_q() {
        let log = logbuf::new_log();
        let mut node = LeiosNode::new(Dashboard::new(
            "relay:3001".into(),
            LEIOS_TESTNET_MAGIC,
            log,
        ));
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        let mut quit = pin!(stream::once(async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            Ok(Event::Key(KeyCode::Char('q').into()))
        }));
        let tip = Point::Specific(1_000, vec![0xCD; 32]);

        let run = node.run(&mut terminal, &mut quit, relay(), std::future::ready(tip));
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("`q` quits after the tip is ready")
            .unwrap();
    }

    #[tokio::test]
    async fn the_tip_from_the_first_connection_starts_chain_sync_on_the_second() {
        use pallas_network2::behavior::responder::{
            ResponderBehavior, ResponderCommand, ResponderEvent,
            handshake::{HandshakeResponder, HandshakeResponderConfig},
        };
        use pallas_network2::interface::TcpListenerInterface;
        use tokio::net::TcpListener;
        use tokio::sync::{mpsc, oneshot};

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

        let (quit_tx, quit_rx) = oneshot::channel::<()>();
        let mut quit = pin!(stream::once(async move {
            let _ = quit_rx.await;
            Ok(Event::Key(KeyCode::Char('q').into()))
        }));
        let log = logbuf::new_log();
        let mut node = LeiosNode::new(Dashboard::new(addr.to_string(), LEIOS_TESTNET_MAGIC, log));
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();

        let (run_res, (first, second)) = tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(
                node.run(&mut terminal, &mut quit, peer.clone(), relay_tip(peer)),
                async {
                    let first = rx.recv().await.expect("first intersection request");
                    let second = rx.recv().await.expect("second intersection request");
                    let _ = quit_tx.send(());
                    (first, second)
                }
            )
        })
        .await
        .expect("both connections should request intersections");

        responder.abort();

        run_res.unwrap();
        assert_eq!(first, vec![Point::Origin]);
        assert_eq!(second, vec![expected_tip, Point::Origin]);
    }
}
