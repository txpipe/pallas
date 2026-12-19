use std::collections::HashMap;

use crate::{Channel, InterfaceCommand, Message as _, OutboundQueue, PeerId, protocol as proto};

use super::{
    AnyMessage, BlockRange, InitiatorBehavior, InitiatorState,
    responder::{ResponderBehavior, ResponderState},
};

/// One peer's pushed requests whose Sent the protocol state has not applied,
/// at most one per channel.
#[derive(Debug, Default)]
pub(crate) struct UnsentRequests {
    by_channel: HashMap<Channel, AnyMessage>,
}

impl UnsentRequests {
    fn contains(&self, msg: &AnyMessage) -> bool {
        self.by_channel
            .get(&msg.channel())
            .is_some_and(|unsent| same_request(unsent, msg))
    }

    fn insert(&mut self, msg: &AnyMessage) -> bool {
        if !is_request(msg) || self.by_channel.contains_key(&msg.channel()) {
            return false;
        }

        self.by_channel.insert(msg.channel(), msg.clone());
        true
    }
}

fn is_request(msg: &AnyMessage) -> bool {
    use proto::{
        blockfetch, chainsync, keepalive, leiosfetch, leiosnotify, peersharing, txsubmission,
    };

    matches!(
        msg,
        AnyMessage::KeepAlive(keepalive::Message::KeepAlive(_))
            | AnyMessage::PeerSharing(peersharing::Message::ShareRequest(_))
            | AnyMessage::BlockFetch(blockfetch::Message::RequestRange(_))
            | AnyMessage::ChainSync(
                chainsync::Message::RequestNext | chainsync::Message::FindIntersect(_)
            )
            | AnyMessage::LeiosNotify(leiosnotify::Message::RequestNext)
            | AnyMessage::LeiosFetch(
                leiosfetch::Message::BlockRequest(_) | leiosfetch::Message::BlockTxsRequest(..)
            )
            | AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(..))
    )
}

/// Whether `msg` is the same request as `unsent`: the same variant with equal
/// fields, compared in place without encoding either message.
///
/// Covers the variants [`is_request`] accepts, the only ones an
/// [`UnsentRequests`] holds. Any other message is never the same request.
fn same_request(unsent: &AnyMessage, msg: &AnyMessage) -> bool {
    use proto::{
        blockfetch, chainsync, keepalive, leiosfetch, leiosnotify, peersharing, txsubmission,
    };

    match (unsent, msg) {
        (
            AnyMessage::KeepAlive(keepalive::Message::KeepAlive(a)),
            AnyMessage::KeepAlive(keepalive::Message::KeepAlive(b)),
        ) => a == b,
        (
            AnyMessage::PeerSharing(peersharing::Message::ShareRequest(a)),
            AnyMessage::PeerSharing(peersharing::Message::ShareRequest(b)),
        ) => a == b,
        (
            AnyMessage::BlockFetch(blockfetch::Message::RequestRange(a)),
            AnyMessage::BlockFetch(blockfetch::Message::RequestRange(b)),
        ) => a == b,
        (
            AnyMessage::ChainSync(chainsync::Message::RequestNext),
            AnyMessage::ChainSync(chainsync::Message::RequestNext),
        ) => true,
        (
            AnyMessage::ChainSync(chainsync::Message::FindIntersect(a)),
            AnyMessage::ChainSync(chainsync::Message::FindIntersect(b)),
        ) => a == b,
        (
            AnyMessage::LeiosNotify(leiosnotify::Message::RequestNext),
            AnyMessage::LeiosNotify(leiosnotify::Message::RequestNext),
        ) => true,
        (
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockRequest(a)),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockRequest(b)),
        ) => a == b,
        (
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockTxsRequest(eb_a, bitmaps_a)),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockTxsRequest(eb_b, bitmaps_b)),
        ) => eb_a == eb_b && bitmaps_a == bitmaps_b,
        (
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(blocking_a, ack_a, req_a)),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(blocking_b, ack_b, req_b)),
        ) => blocking_a == blocking_b && ack_a == ack_b && req_a == req_b,
        _ => false,
    }
}

impl InitiatorState {
    fn can_apply(&self, msg: &AnyMessage) -> bool {
        match msg {
            AnyMessage::KeepAlive(m) => self.keepalive.apply(m).is_ok(),
            AnyMessage::PeerSharing(m) => self.peersharing.apply(m).is_ok(),
            AnyMessage::BlockFetch(m) => self.blockfetch.apply(m).is_ok(),
            AnyMessage::ChainSync(m) => self.chainsync.apply(m).is_ok(),
            AnyMessage::LeiosNotify(m) => self.leios_notify.apply(m).is_ok(),
            AnyMessage::LeiosFetch(m) => self.leios_fetch.apply(m).is_ok(),
            AnyMessage::Handshake(_) | AnyMessage::TxSubmission(_) => false,
        }
    }

    /// Pushes `msg` when it is a request, its channel has no unsent request,
    /// and the protocol state can apply it.
    pub(crate) fn try_send_request(
        &mut self,
        pid: &PeerId,
        msg: AnyMessage,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) -> bool {
        if !self.can_apply(&msg) || !self.unsent.insert(&msg) {
            return false;
        }

        outbound.push_ready(InterfaceCommand::Send(pid.clone(), msg));
        true
    }

    /// Marks a chain sync `RequestNext` as deferred.
    pub(crate) fn defer_sync_next(&mut self) {
        self.sync_next_deferred = true;
    }

    /// Pushes the deferred `RequestNext`, if one is deferred, through
    /// [`Self::try_send_request`] and clears `sync_next_deferred` when it is
    /// pushed.
    pub(crate) fn try_send_deferred_next(
        &mut self,
        pid: &PeerId,
        outbound: &mut OutboundQueue<InitiatorBehavior>,
    ) -> bool {
        let next = AnyMessage::ChainSync(proto::chainsync::Message::RequestNext);

        if !self.sync_next_deferred || !self.try_send_request(pid, next, outbound) {
            return false;
        }

        self.sync_next_deferred = false;
        true
    }

    /// Removes and returns this peer's unsent block fetch range.
    pub(crate) fn take_unsent_range(&mut self) -> Option<BlockRange> {
        match self
            .unsent
            .by_channel
            .remove(&proto::blockfetch::CHANNEL_ID)
        {
            Some(AnyMessage::BlockFetch(proto::blockfetch::Message::RequestRange(range))) => {
                Some(range)
            }
            _ => None,
        }
    }

    /// Drops the unsent copy of `msg` when the protocol state before `msg`
    /// can apply it.
    pub(crate) fn clear_unsent(&mut self, msg: &AnyMessage) {
        if self.unsent.contains(msg) && self.can_apply(msg) {
            self.unsent.by_channel.remove(&msg.channel());
        }
    }
}

impl ResponderState {
    fn can_apply(&self, msg: &AnyMessage) -> bool {
        match msg {
            AnyMessage::TxSubmission(m) => self.tx_submission.apply(m).is_ok(),
            _ => false,
        }
    }

    /// Pushes `msg` when it is a request, its channel has no unsent request,
    /// and the protocol state can apply it.
    pub(crate) fn try_send_request(
        &mut self,
        pid: &PeerId,
        msg: AnyMessage,
        outbound: &mut OutboundQueue<ResponderBehavior>,
    ) -> bool {
        if !self.can_apply(&msg) || !self.unsent.insert(&msg) {
            return false;
        }

        outbound.push_ready(InterfaceCommand::Send(pid.clone(), msg));
        true
    }

    /// Drops the unsent copy of `msg` when the protocol state before `msg`
    /// can apply it.
    pub(crate) fn clear_unsent(&mut self, msg: &AnyMessage) {
        if self.unsent.contains(msg) && self.can_apply(msg) {
            self.unsent.by_channel.remove(&msg.channel());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::{
        Point, blockfetch, chainsync, keepalive, leiosfetch, leiosnotify, peersharing, txsubmission,
    };

    fn point(slot: u64, byte: u8) -> Point {
        Point::new(slot, vec![byte; 32])
    }

    // One of each request variant `is_request` accepts.
    fn requests() -> Vec<AnyMessage> {
        vec![
            AnyMessage::KeepAlive(keepalive::Message::KeepAlive(7)),
            AnyMessage::PeerSharing(peersharing::Message::ShareRequest(10)),
            AnyMessage::BlockFetch(blockfetch::Message::RequestRange((
                point(100, 0x01),
                point(200, 0x02),
            ))),
            AnyMessage::ChainSync(chainsync::Message::RequestNext),
            AnyMessage::ChainSync(chainsync::Message::FindIntersect(vec![
                point(100, 0x01),
                Point::Origin,
            ])),
            AnyMessage::LeiosNotify(leiosnotify::Message::RequestNext),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockRequest(point(300, 0x03))),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockTxsRequest(
                point(300, 0x03),
                leiosfetch::Bitmaps::from_indices([0, 5, 70]),
            )),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(true, 2, 3)),
        ]
    }

    // For each request with fields, copies of the same variant that differ in
    // one field each.
    fn changed_requests() -> Vec<AnyMessage> {
        vec![
            AnyMessage::KeepAlive(keepalive::Message::KeepAlive(8)),
            AnyMessage::PeerSharing(peersharing::Message::ShareRequest(11)),
            AnyMessage::BlockFetch(blockfetch::Message::RequestRange((
                point(100, 0x01),
                point(201, 0x02),
            ))),
            AnyMessage::BlockFetch(blockfetch::Message::RequestRange((
                point(100, 0x09),
                point(200, 0x02),
            ))),
            AnyMessage::ChainSync(chainsync::Message::FindIntersect(vec![point(100, 0x01)])),
            AnyMessage::ChainSync(chainsync::Message::FindIntersect(vec![
                Point::Origin,
                point(100, 0x01),
            ])),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockRequest(point(301, 0x03))),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockTxsRequest(
                point(301, 0x03),
                leiosfetch::Bitmaps::from_indices([0, 5, 70]),
            )),
            AnyMessage::LeiosFetch(leiosfetch::Message::BlockTxsRequest(
                point(300, 0x03),
                leiosfetch::Bitmaps::from_indices([0, 5]),
            )),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(false, 2, 3)),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(true, 1, 3)),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxIds(true, 2, 4)),
        ]
    }

    // Messages on the request channels that are not requests. The keepalive
    // response carries the same cookie as the request in `requests()`.
    fn non_requests() -> Vec<AnyMessage> {
        vec![
            AnyMessage::KeepAlive(keepalive::Message::ResponseKeepAlive(7)),
            AnyMessage::KeepAlive(keepalive::Message::Done),
            AnyMessage::PeerSharing(peersharing::Message::Done),
            AnyMessage::BlockFetch(blockfetch::Message::ClientDone),
            AnyMessage::ChainSync(chainsync::Message::AwaitReply),
            AnyMessage::ChainSync(chainsync::Message::Done),
            AnyMessage::LeiosNotify(leiosnotify::Message::Quit),
            AnyMessage::LeiosFetch(leiosfetch::Message::Done),
            AnyMessage::TxSubmission(txsubmission::Message::RequestTxs(vec![])),
            AnyMessage::TxSubmission(txsubmission::Message::Done),
        ]
    }

    #[test]
    fn each_request_matches_its_copy() {
        for request in requests() {
            assert!(is_request(&request), "not a request: {request:?}");
            assert!(
                same_request(&request, &request.clone()),
                "copy does not match: {request:?}",
            );
        }
    }

    #[test]
    fn changed_field_does_not_match() {
        for request in requests() {
            for changed in changed_requests() {
                assert!(
                    !same_request(&request, &changed),
                    "{request:?} matched {changed:?}",
                );
            }
        }
    }

    #[test]
    fn non_request_does_not_match() {
        for request in requests() {
            for other in non_requests() {
                assert!(
                    !same_request(&request, &other),
                    "{request:?} matched {other:?}",
                );
            }
        }
    }

    // The comparison gives the same answer as the encoding comparison it
    // replaces, for every stored request against every sample message.
    #[test]
    fn agrees_with_encoded_comparison() {
        let all: Vec<AnyMessage> = requests()
            .into_iter()
            .chain(changed_requests())
            .chain(non_requests())
            .collect();
        for request in requests().iter().chain(changed_requests().iter()) {
            for msg in &all {
                let encoded =
                    request.channel() == msg.channel() && request.payload() == msg.payload();
                assert_eq!(
                    same_request(request, msg),
                    encoded,
                    "{request:?} against {msg:?}",
                );
            }
        }
    }

    #[test]
    fn contains_only_the_stored_request() {
        let mut unsent = UnsentRequests::default();
        let range = requests()[2].clone();
        assert!(unsent.insert(&range));

        assert!(unsent.contains(&range.clone()));
        assert!(!unsent.contains(&changed_requests()[2]), "other range");
        assert!(
            !unsent.contains(&AnyMessage::BlockFetch(blockfetch::Message::ClientDone)),
            "non-request on the same channel",
        );
        assert!(
            !unsent.contains(&AnyMessage::ChainSync(chainsync::Message::RequestNext)),
            "request on a channel with nothing unsent",
        );
    }
}
