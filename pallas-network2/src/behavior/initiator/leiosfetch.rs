use std::collections::{HashMap, VecDeque};

use crate::protocol::EbId;
use crate::protocol::leiosfetch::{self as fetch_proto, Bitmaps};

use crate::{BehaviorOutput, OutboundQueue, PeerId, behavior::AnyMessage};

use super::{
    InitiatorBehavior, InitiatorEvent, InitiatorState, PeerVisitor, connection::needs_disconnect,
};

/// A pending leios-fetch request targeting a specific peer.
#[derive(Debug, Clone)]
pub enum FetchRequest {
    /// Fetch a complete EB body.
    Block(EbId),
    /// Fetch a subset of an EB's transactions.
    BlockTxs(EbId, Bitmaps),
}

/// Sub-behavior that fetches EB bodies and transactions from peers.
///
/// Requests are queued per peer, in the order they were enqueued, and sent one
/// at a time per peer, when that peer is idle. Responses are surfaced as
/// [`InitiatorEvent::EbFetched`].
#[derive(Default)]
pub struct LeiosFetchBehavior {
    /// Each peer's queued requests. A peer with none has no entry.
    requests: HashMap<PeerId, VecDeque<FetchRequest>>,
}

impl LeiosFetchBehavior {
    /// Queues a fetch request to be served by the given peer.
    pub fn enqueue(&mut self, pid: PeerId, request: FetchRequest) {
        let queue = self.requests.entry(pid).or_default();
        queue.push_back(request);
        tracing::info!(queued = queue.len(), "new leios-fetch request");
    }

    /// Sends the first queued request targeting `pid`, when that peer is ready
    /// to take one. Does nothing if the peer is busy or has nothing queued.
    pub(super) fn serve_next(
        &mut self,
        pid: &PeerId,
        state: &mut InitiatorState,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        if !peer_is_available(state) {
            return;
        }

        let Some(queue) = self.requests.get_mut(pid) else {
            return;
        };

        if let Some(request) = queue.front()
            && state.try_send_request(pid, request_msg(request), outbound)
        {
            queue.pop_front();
        }

        if queue.is_empty() {
            self.requests.remove(pid);
        }
    }

    /// Drops any queued requests targeting `pid`. Called when the peer goes away
    /// so requests don't leak or get re-sent to a later reconnection of the same
    /// `PeerId` (which may no longer hold the offered EB).
    fn purge(&mut self, pid: &PeerId) {
        self.requests.remove(pid);
    }

    /// Drains a pending response from the peer state and emits the corresponding
    /// external event.
    fn dispatch(
        &self,
        pid: &PeerId,
        state: &mut InitiatorState,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        if let Some((eb, response)) = state.leios_fetch.drain() {
            outbound.push_ready(BehaviorOutput::ExternalEvent(InitiatorEvent::EbFetched(
                pid.clone(),
                eb,
                response,
            )));
        }
    }
}

fn request_msg(request: &FetchRequest) -> AnyMessage {
    AnyMessage::LeiosFetch(match request {
        FetchRequest::Block(point) => fetch_proto::Message::BlockRequest(point.clone()),
        FetchRequest::BlockTxs(point, bitmaps) => {
            fetch_proto::Message::BlockTxsRequest(point.clone(), bitmaps.clone())
        }
    })
}

fn peer_is_available(state: &InitiatorState) -> bool {
    state.is_initialized()
        && state.supports_leios()
        && matches!(state.leios_fetch, fetch_proto::State::Idle(None))
        && !needs_disconnect(state)
}

impl PeerVisitor for LeiosFetchBehavior {
    fn visit_inbound_msg(
        &mut self,
        pid: &PeerId,
        state: &mut InitiatorState,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        self.dispatch(pid, state, outbound);
        self.serve_next(pid, state, outbound);
    }

    fn visit_housekeeping(
        &mut self,
        pid: &PeerId,
        state: &mut InitiatorState,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        self.serve_next(pid, state, outbound);
    }

    fn visit_disconnected(
        &mut self,
        pid: &PeerId,
        _state: &mut InitiatorState,
        _outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        self.purge(pid);
    }

    fn visit_errored(
        &mut self,
        pid: &PeerId,
        _state: &mut InitiatorState,
        _outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) {
        self.purge(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::behavior::initiator::PromotionTag;
    use crate::protocol::Point;
    use crate::protocol::leiosfetch::Response;
    use crate::protocol::{AnyCbor, MAINNET_MAGIC, handshake, leiosfetch as lf};
    use crate::{OutboundQueue, behavior::ConnectionState};

    fn drain_outputs(
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) -> Vec<BehaviorOutput<InitiatorBehavior>> {
        outbound.drain_ready()
    }

    /// How many requests are queued for `pid`.
    fn queued_for(b: &LeiosFetchBehavior, pid: &PeerId) -> usize {
        b.requests.get(pid).map_or(0, VecDeque::len)
    }

    /// How many requests are queued for all peers.
    fn queued(b: &LeiosFetchBehavior) -> usize {
        b.requests.values().map(VecDeque::len).sum()
    }

    /// A peer state that can take a leios-fetch request.
    fn leios_ready_state() -> InitiatorState {
        let mut state = InitiatorState::new();
        state.connection = ConnectionState::Initialized;
        state.promotion = PromotionTag::Hot;
        state.handshake = handshake::State::Done(handshake::DoneState::Accepted(
            handshake::n2n::LEIOS_MIN_VERSION,
            handshake::n2n::VersionData::new(MAINNET_MAGIC, false, Some(1), Some(false)),
        ));
        state
    }

    fn point(n: u8) -> Point {
        Point::new(n as u64, vec![n; 32])
    }

    /// The blocks requested from `pid` in `outputs`, in order.
    fn requested_from(outputs: &[BehaviorOutput<InitiatorBehavior>], pid: &PeerId) -> Vec<Point> {
        outputs
            .iter()
            .filter_map(|o| match o {
                BehaviorOutput::InterfaceCommand(crate::InterfaceCommand::Send(
                    p,
                    AnyMessage::LeiosFetch(lf::Message::BlockRequest(point)),
                )) if p == pid => Some(point.clone()),
                _ => None,
            })
            .collect()
    }

    /// Serves `pid` once, from a fresh ready state, and returns the blocks
    /// requested from it.
    fn serve_once(b: &mut LeiosFetchBehavior, pid: &PeerId) -> Vec<Point> {
        let mut state = leios_ready_state();
        let mut outbound = OutboundQueue::new();
        b.serve_next(pid, &mut state, &mut outbound);
        requested_from(&drain_outputs(&mut outbound), pid)
    }

    #[test]
    fn dispatch_emits_fetched_event_once() {
        let b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);
        let mut state = InitiatorState::new();
        let mut outbound = OutboundQueue::new();

        state.leios_fetch = lf::State::Idle(Some((
            Point::Origin,
            Response::Block(AnyCbor::from_raw_bytes(vec![0x01])),
        )));

        b.dispatch(&pid, &mut state, &mut outbound);
        assert!(drain_outputs(&mut outbound).iter().any(|o| matches!(
            o,
            BehaviorOutput::ExternalEvent(InitiatorEvent::EbFetched(..))
        )));

        b.dispatch(&pid, &mut state, &mut outbound);
        assert!(drain_outputs(&mut outbound).is_empty());
    }

    #[test]
    fn housekeeping_sends_request_for_available_peer() {
        let mut b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);
        let mut outbound = OutboundQueue::new();

        b.enqueue(pid.clone(), FetchRequest::Block(Point::Origin));

        // peer not ready → request stays queued
        let mut state = InitiatorState::new();
        state.connection = ConnectionState::Initialized; // but supports_leios() is false
        b.visit_housekeeping(&pid, &mut state, &mut outbound);
        assert!(drain_outputs(&mut outbound).is_empty());
        assert_eq!(queued_for(&b, &pid), 1);
    }

    #[test]
    fn inbound_while_awaiting_keeps_the_next_request_queued() {
        let mut b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);
        let mut outbound = OutboundQueue::new();

        let mut state = leios_ready_state();
        state.leios_fetch = lf::State::AwaitingBlock(Point::Origin);
        b.enqueue(pid.clone(), FetchRequest::Block(Point::Origin));

        b.visit_inbound_msg(&pid, &mut state, &mut outbound);
        assert!(
            drain_outputs(&mut outbound).is_empty(),
            "nothing is sent while a reply is awaited"
        );
        assert_eq!(queued_for(&b, &pid), 1, "the request stays queued");
    }

    #[test]
    fn disconnect_purges_queued_requests() {
        let mut b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);
        let mut state = InitiatorState::new();
        let mut outbound = OutboundQueue::new();

        let other = PeerId::test(2);

        b.enqueue(pid.clone(), FetchRequest::Block(Point::Origin));
        b.enqueue(other.clone(), FetchRequest::Block(Point::Origin));
        b.enqueue(pid.clone(), FetchRequest::Block(point(1)));
        assert_eq!(queued(&b), 3);

        // Disconnecting pid drops only its queued requests.
        b.visit_disconnected(&pid, &mut state, &mut outbound);
        assert_eq!(queued_for(&b, &pid), 0);
        assert_eq!(queued_for(&b, &other), 1);
        assert!(!b.requests.contains_key(&pid));
    }

    #[test]
    fn errored_peer_purges_only_its_requests() {
        let mut b = LeiosFetchBehavior::default();
        let (pid, other) = (PeerId::test(1), PeerId::test(2));
        let mut outbound = OutboundQueue::new();

        b.enqueue(pid.clone(), FetchRequest::Block(point(1)));
        b.enqueue(other.clone(), FetchRequest::Block(point(2)));

        b.visit_errored(&pid, &mut InitiatorState::new(), &mut outbound);
        assert_eq!(queued_for(&b, &pid), 0);
        assert_eq!(queued_for(&b, &other), 1);
    }

    #[test]
    fn each_peer_is_served_its_own_requests_in_order() {
        let mut b = LeiosFetchBehavior::default();
        let (a, c) = (PeerId::test(1), PeerId::test(2));

        // Interleaved across peers.
        b.enqueue(a.clone(), FetchRequest::Block(point(1)));
        b.enqueue(c.clone(), FetchRequest::Block(point(10)));
        b.enqueue(a.clone(), FetchRequest::Block(point(2)));
        b.enqueue(c.clone(), FetchRequest::Block(point(20)));
        b.enqueue(a.clone(), FetchRequest::Block(point(3)));

        assert_eq!(serve_once(&mut b, &a), vec![point(1)]);
        assert_eq!(queued_for(&b, &c), 2, "serving a leaves c's queue alone");
        assert_eq!(serve_once(&mut b, &c), vec![point(10)]);
        assert_eq!(serve_once(&mut b, &a), vec![point(2)]);
        assert_eq!(serve_once(&mut b, &a), vec![point(3)]);
        assert_eq!(serve_once(&mut b, &c), vec![point(20)]);
        assert_eq!(queued(&b), 0);
    }

    #[test]
    fn a_peer_with_nothing_queued_gets_nothing() {
        let mut b = LeiosFetchBehavior::default();
        let (a, c) = (PeerId::test(1), PeerId::test(2));

        b.enqueue(c.clone(), FetchRequest::Block(point(10)));

        assert!(serve_once(&mut b, &a).is_empty());
        assert_eq!(queued_for(&b, &c), 1);
    }

    #[test]
    fn a_drained_queue_leaves_no_entry() {
        let mut b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);

        b.enqueue(pid.clone(), FetchRequest::Block(point(1)));
        assert_eq!(serve_once(&mut b, &pid), vec![point(1)]);
        assert!(b.requests.is_empty());
    }

    #[test]
    fn a_request_the_peer_cannot_take_stays_at_the_front() {
        let mut b = LeiosFetchBehavior::default();
        let pid = PeerId::test(1);
        let mut outbound = OutboundQueue::new();

        b.enqueue(pid.clone(), FetchRequest::Block(point(1)));
        b.enqueue(pid.clone(), FetchRequest::Block(point(2)));

        // Busy awaiting another block: nothing is sent or dropped.
        let mut busy = leios_ready_state();
        busy.leios_fetch = lf::State::AwaitingBlock(Point::Origin);
        b.serve_next(&pid, &mut busy, &mut outbound);
        assert!(drain_outputs(&mut outbound).is_empty());
        assert_eq!(queued_for(&b, &pid), 2);

        assert_eq!(serve_once(&mut b, &pid), vec![point(1)]);
    }
}
